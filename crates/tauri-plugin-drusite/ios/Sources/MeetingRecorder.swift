// SPDX-License-Identifier: AGPL-3.0-or-later

import AVFoundation
import Foundation
import Tauri

class RecordArgs: Decodable { let path: String }

/// Recording a meeting natively, so it goes on with the screen locked: AVAudioRecorder writing
/// AAC, with the app's `audio` background mode keeping it running. The file is ADTS (an `.aac`
/// stream of frames) rather than M4A, whose index is only written at the end: if iOS ends the
/// app partway, the file still holds everything up to that moment.
///
/// A phone call (or Siri, or an alarm) interrupts the recording. iOS pauses it; the app shows
/// "Paused for a call. Resume" and waits for the person, as Voice Memos does.
final class MeetingRecorder: NSObject, AVAudioRecorderDelegate {
  private var recorder: AVAudioRecorder?
  private var url: URL?
  /// Seconds recorded before the current stretch.
  private var before: TimeInterval = 0
  /// When the current stretch started; nil while paused.
  private var since: Date?
  private var interrupted = false
  private var problem: String?
  private var observing = false
  /// Where all of the recorder's work happens, one call at a time. Not the main thread:
  /// starting AVAudioRecorder can wait on the audio system (Apple flags it as a hang risk), and
  /// the app's window must keep drawing meanwhile.
  private let work = DispatchQueue(label: "dev.drusite.meeting-recorder", qos: .userInitiated)

  private var seconds: TimeInterval {
    before + (since.map { Date().timeIntervalSince($0) } ?? 0)
  }

  private var device: String {
    AVAudioSession.sharedInstance().currentRoute.inputs.first?.portName ?? "the microphone"
  }

  private static let denied =
    "Drusite can't use the microphone. Allow it in Settings › Drusite › Microphone."

  func start(_ invoke: Invoke) throws {
    let args = try invoke.parseArgs(RecordArgs.self)
    let session = AVAudioSession.sharedInstance()
    let begin = {
      self.work.async {
        do {
          invoke.resolve(try self.begin(path: args.path))
        } catch {
          invoke.reject(error.localizedDescription)
        }
      }
    }
    switch session.recordPermission {
    case .granted: begin()
    case .denied: invoke.reject(Self.denied)
    default:
      session.requestRecordPermission { granted in
        if granted { begin() } else { invoke.reject(Self.denied) }
      }
    }
  }

  private func begin(path: String) throws -> [String: Any] {
    if recorder != nil {
      throw NSError(
        domain: "drusite", code: 2,
        userInfo: [
          NSLocalizedDescriptionKey: "A meeting is already being recorded. Stop it first."
        ])
    }
    let session = AVAudioSession.sharedInstance()
    try session.setCategory(
      .playAndRecord, mode: .default, options: [.allowBluetooth, .defaultToSpeaker])
    try session.setActive(true)
    let url = URL(fileURLWithPath: path)
    try? FileManager.default.createDirectory(
      at: url.deletingLastPathComponent(), withIntermediateDirectories: true)
    // Mono speech: 16 kHz AAC at 32 kbit/s, about 15 MB an hour.
    let settings: [String: Any] = [
      AVFormatIDKey: kAudioFormatMPEG4AAC,
      AVSampleRateKey: 16_000,
      AVNumberOfChannelsKey: 1,
      AVEncoderBitRateKey: 32_000,
      AVEncoderAudioQualityKey: AVAudioQuality.high.rawValue,
    ]
    let recorder = try AVAudioRecorder(url: url, settings: settings)
    recorder.delegate = self
    recorder.isMeteringEnabled = true
    guard recorder.record() else {
      try? session.setActive(false)
      throw NSError(
        domain: "drusite", code: 3,
        userInfo: [NSLocalizedDescriptionKey: "The microphone couldn't start."])
    }
    self.recorder = recorder
    self.url = url
    before = 0
    since = Date()
    interrupted = false
    problem = nil
    if !observing {
      observing = true
      NotificationCenter.default.addObserver(
        self, selector: #selector(interruption(_:)),
        name: AVAudioSession.interruptionNotification, object: session)
    }
    return ["device": device, "computerSound": false]
  }

  @objc private func interruption(_ note: Notification) {
    guard
      let raw = note.userInfo?[AVAudioSessionInterruptionTypeKey] as? UInt,
      let type = AVAudioSession.InterruptionType(rawValue: raw)
    else { return }
    work.async {
      guard self.recorder != nil else { return }
      if type == .began, let started = self.since {
        // iOS has paused the recorder; the time stops here.
        self.before += Date().timeIntervalSince(started)
        self.since = nil
        self.interrupted = true
      }
      // When it ends the recording stays paused, for the person to resume.
    }
  }

  func status(_ invoke: Invoke) {
    work.async {
      guard let recorder = self.recorder else {
        invoke.resolve(["recording": false, "seconds": 0, "level": 0, "paused": false])
        return
      }
      var level: Float = 0
      if self.since != nil {
        recorder.updateMeters()
        let rms = pow(10, recorder.averagePower(forChannel: 0) / 20)
        level = min(1, rms * 6)
      }
      var answer: [String: Any] = [
        "recording": true,
        "seconds": self.seconds,
        "level": level,
        "paused": self.since == nil,
        "interrupted": self.interrupted,
        "stopped": false,
        "device": self.device,
      ]
      if let problem = self.problem { answer["problem"] = problem }
      invoke.resolve(answer)
    }
  }

  func pause(_ invoke: Invoke) {
    work.async {
      if let recorder = self.recorder, let started = self.since {
        recorder.pause()
        self.before += Date().timeIntervalSince(started)
        self.since = nil
      }
      invoke.resolve()
    }
  }

  func resume(_ invoke: Invoke) {
    work.async {
      guard let recorder = self.recorder, self.since == nil else {
        invoke.resolve()
        return
      }
      do {
        // After a call the session has to be taken back.
        try AVAudioSession.sharedInstance().setActive(true)
      } catch {
        invoke.reject("The microphone is still in use by the call.")
        return
      }
      if recorder.record() {
        self.since = Date()
        self.interrupted = false
        invoke.resolve()
      } else {
        invoke.reject("The recording couldn't go on.")
      }
    }
  }

  private func end() -> TimeInterval {
    let total = seconds
    recorder?.stop()
    recorder = nil
    since = nil
    try? AVAudioSession.sharedInstance().setActive(false, options: .notifyOthersOnDeactivation)
    return total
  }

  func stop(_ invoke: Invoke) {
    work.async {
      guard self.recorder != nil, let url = self.url else {
        invoke.reject("Nothing is being recorded.")
        return
      }
      let total = self.end()
      invoke.resolve(["path": url.path, "seconds": total])
    }
  }

  func discard(_ invoke: Invoke) {
    work.async {
      if self.recorder != nil {
        _ = self.end()
        if let url = self.url { try? FileManager.default.removeItem(at: url) }
      }
      invoke.resolve()
    }
  }

  func audioRecorderEncodeErrorDidOccur(_ recorder: AVAudioRecorder, error: Error?) {
    work.async {
      self.problem =
        "The recording stopped writing: \(error?.localizedDescription ?? "unknown error"). What was recorded before is kept."
    }
  }
}

extension DrusitePlugin {
  @objc public func startRecording(_ invoke: Invoke) throws { try meetings.start(invoke) }
  @objc public func recordingStatus(_ invoke: Invoke) { meetings.status(invoke) }
  @objc public func pauseRecording(_ invoke: Invoke) { meetings.pause(invoke) }
  @objc public func resumeRecording(_ invoke: Invoke) { meetings.resume(invoke) }
  @objc public func stopRecording(_ invoke: Invoke) { meetings.stop(invoke) }
  @objc public func discardRecording(_ invoke: Invoke) { meetings.discard(invoke) }
}
