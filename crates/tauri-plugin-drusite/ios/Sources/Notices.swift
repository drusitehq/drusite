// SPDX-License-Identifier: AGPL-3.0-or-later

import Foundation
import UserNotifications

/// Notifications (crates/tauri-plugin-drusite/src/notify.rs): meeting reminders scheduled with
/// iOS ahead of time, so they come with the app closed, and requests from new devices, shown at
/// once. No push service. A tap opens the app with what was tapped, kept until the UI takes it
/// (`takeClicks`); Snooze schedules the reminder again without opening the app.
final class Notices: NSObject, UNUserNotificationCenterDelegate {
  static let shared = Notices()
  private let clicksKey = "app.drusite.notices.clicks"
  private let scheduledKey = "app.drusite.notices.scheduled"
  private let snoozeSeconds: TimeInterval = 5 * 60

  /// Set as the center's delegate when the plugin starts, before the app finishes launching, so
  /// a tap that launched it is delivered.
  func start() {
    let center = UNUserNotificationCenter.current()
    center.delegate = self
    func category(_ id: String, _ buttons: [(String, String)]) -> UNNotificationCategory {
      UNNotificationCategory(
        identifier: id,
        actions: buttons.map { action, title in
          UNNotificationAction(
            identifier: action, title: title, options: action == "snooze" ? [] : [.foreground])
        },
        intentIdentifiers: [], options: [.customDismissAction])
    }
    center.setNotificationCategories([
      category(
        "meeting",
        [
          ("join-transcribe", "Join and transcribe"), ("transcribe", "Transcribe only"),
          ("join", "Join only"), ("snooze", "Snooze 5 minutes"),
        ]),
      category("meeting-nolink", [("transcribe", "Transcribe"), ("snooze", "Snooze 5 minutes")]),
    ])
  }

  func permission(_ done: @escaping (String) -> Void) {
    UNUserNotificationCenter.current().getNotificationSettings { settings in
      switch settings.authorizationStatus {
      case .authorized, .provisional, .ephemeral: done("granted")
      case .denied: done("denied")
      default: done("prompt")
      }
    }
  }

  func request(_ done: @escaping (String) -> Void) {
    UNUserNotificationCenter.current().requestAuthorization(options: [.alert, .sound]) { _, _ in
      self.permission(done)
    }
  }

  private func content(_ note: [String: Any]) -> UNMutableNotificationContent {
    let content = UNMutableNotificationContent()
    content.title = note["title"] as? String ?? ""
    content.body = note["body"] as? String ?? ""
    content.categoryIdentifier = note["kind"] as? String ?? ""
    content.sound = .default
    content.userInfo = ["note": note]
    if (note["kind"] as? String ?? "").hasPrefix("meeting") {
      content.interruptionLevel = .timeSensitive
    }
    return content
  }

  private func add(_ note: [String: Any], after seconds: TimeInterval) {
    guard let id = note["id"] as? String else { return }
    let trigger =
      seconds > 1 ? UNTimeIntervalNotificationTrigger(timeInterval: seconds, repeats: false) : nil
    UNUserNotificationCenter.current().add(
      UNNotificationRequest(identifier: id, content: content(note), trigger: trigger))
  }

  func show(_ note: [String: Any]) { add(note, after: 0) }

  func withdraw(_ id: String) {
    let center = UNUserNotificationCenter.current()
    center.removeDeliveredNotifications(withIdentifiers: [id])
    center.removePendingNotificationRequests(withIdentifiers: [id])
  }

  /// Replaces the scheduled reminders with `notes` (iOS keeps at most 64 waiting).
  func schedule(_ notes: [[String: Any]]) {
    let before = UserDefaults.standard.stringArray(forKey: scheduledKey) ?? []
    let ids = notes.compactMap { $0["id"] as? String }
    let gone = before.filter { !ids.contains($0) }
    UNUserNotificationCenter.current().removePendingNotificationRequests(withIdentifiers: gone)
    UserDefaults.standard.set(ids, forKey: scheduledKey)
    let now = Date().timeIntervalSince1970 * 1000
    for note in notes {
      let at = (note["at"] as? NSNumber)?.doubleValue ?? now
      add(note, after: max(0, (at - now) / 1000))
    }
  }

  func takeClicks() -> [[String: Any]] {
    let clicks = UserDefaults.standard.array(forKey: clicksKey) as? [[String: Any]] ?? []
    UserDefaults.standard.set([], forKey: clicksKey)
    return clicks
  }

  /// Shown while the app is open too: a reminder matters whatever's on screen.
  func userNotificationCenter(
    _ center: UNUserNotificationCenter, willPresent notification: UNNotification,
    withCompletionHandler done: @escaping (UNNotificationPresentationOptions) -> Void
  ) {
    done([.banner, .list, .sound])
  }

  func userNotificationCenter(
    _ center: UNUserNotificationCenter, didReceive response: UNNotificationResponse,
    withCompletionHandler done: @escaping () -> Void
  ) {
    defer { done() }
    guard let note = response.notification.request.content.userInfo["note"] as? [String: Any]
    else { return }
    let action: String
    switch response.actionIdentifier {
    case UNNotificationDefaultActionIdentifier: action = "open"
    case UNNotificationDismissActionIdentifier: return
    case "snooze":
      add(note, after: snoozeSeconds)
      return
    default: action = response.actionIdentifier
    }
    var clicks = UserDefaults.standard.array(forKey: clicksKey) as? [[String: Any]] ?? []
    clicks.append([
      "id": note["id"] as? String ?? "", "kind": note["kind"] as? String ?? "", "action": action,
      "data": note["data"] as? String ?? "",
    ])
    UserDefaults.standard.set(clicks, forKey: clicksKey)
  }
}
