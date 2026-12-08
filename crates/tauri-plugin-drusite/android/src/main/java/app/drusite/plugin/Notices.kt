// SPDX-License-Identifier: AGPL-3.0-or-later

package app.drusite.plugin

import android.app.AlarmManager
import android.app.NotificationChannel
import android.app.NotificationManager
import android.app.PendingIntent
import android.content.BroadcastReceiver
import android.content.Context
import android.content.Intent
import android.os.Build
import androidx.core.app.NotificationCompat
import androidx.core.app.NotificationManagerCompat
import org.json.JSONArray
import org.json.JSONObject

/// Notifications (crates/tauri-plugin-drusite/src/notify.rs): meeting reminders, scheduled with
/// AlarmManager ahead of time so they come with the app closed (exact when Drusite may set exact
/// alarms, else within Android's window), and requests from new devices, shown at once. No push
/// service. A tap opens the app with what was tapped; the UI takes it (`takeClicks`). Snooze
/// sets the alarm again without opening the app. Alarms are set again after a restart.
internal object Notices {
  private const val PREFS = "app.drusite.notices"
  private const val SCHEDULED = "scheduled"
  private const val CLICKS = "clicks"
  const val MEETINGS = "meetings"
  const val APPROVALS = "approvals"
  const val DUE = "app.drusite.NOTE_DUE"
  const val SNOOZE = "app.drusite.NOTE_SNOOZE"
  const val EXTRA_NOTE = "drusite.note"
  const val EXTRA_ACTION = "drusite.action"
  private const val SNOOZE_MS = 5 * 60 * 1000L

  /// Android shows at most three buttons: Transcribe only is a tap on the notification away (it
  /// opens the meeting's notes, with Start transcribing).
  private val buttons = mapOf(
    "meeting" to listOf("join-transcribe" to "Join and transcribe", "join" to "Join only", "snooze" to "Snooze 5 min"),
    "meeting-nolink" to listOf("transcribe" to "Transcribe", "snooze" to "Snooze 5 min"),
  )

  private fun prefs(context: Context) = context.getSharedPreferences(PREFS, Context.MODE_PRIVATE)

  private fun channels(context: Context) {
    if (Build.VERSION.SDK_INT < 26) return
    val manager = context.getSystemService(Context.NOTIFICATION_SERVICE) as NotificationManager
    if (manager.getNotificationChannel(MEETINGS) == null) {
      manager.createNotificationChannel(
        NotificationChannel(MEETINGS, "Meeting reminders", NotificationManager.IMPORTANCE_HIGH).apply {
          description = "A few minutes before meetings in your calendars, with Join and transcribe."
        })
    }
    if (manager.getNotificationChannel(APPROVALS) == null) {
      manager.createNotificationChannel(
        NotificationChannel(APPROVALS, "New devices", NotificationManager.IMPORTANCE_HIGH).apply {
          description = "When a device you signed in on asks for your encryption keys."
        })
    }
  }

  private fun number(id: String) = id.hashCode()

  /// Opens the app with what was tapped: the notification (`open`) or one of its buttons.
  private fun opening(context: Context, note: JSONObject, action: String): PendingIntent? {
    val launch = context.packageManager.getLaunchIntentForPackage(context.packageName) ?: return null
    launch.addFlags(Intent.FLAG_ACTIVITY_SINGLE_TOP or Intent.FLAG_ACTIVITY_CLEAR_TOP)
      .putExtra(EXTRA_NOTE, note.toString())
      .putExtra(EXTRA_ACTION, action)
    return PendingIntent.getActivity(
      context, (note.optString("id") + action).hashCode(), launch,
      PendingIntent.FLAG_UPDATE_CURRENT or PendingIntent.FLAG_IMMUTABLE)
  }

  fun show(context: Context, note: JSONObject) {
    channels(context)
    if (!NotificationManagerCompat.from(context).areNotificationsEnabled()) return
    val kind = note.optString("kind")
    val meeting = kind.startsWith("meeting")
    val builder = NotificationCompat.Builder(context, if (meeting) MEETINGS else APPROVALS)
      .setSmallIcon(context.applicationInfo.icon)
      .setContentTitle(note.optString("title"))
      .setContentText(note.optString("body"))
      .setAutoCancel(true)
      .setPriority(NotificationCompat.PRIORITY_HIGH)
      .setCategory(if (meeting) NotificationCompat.CATEGORY_REMINDER else NotificationCompat.CATEGORY_MESSAGE)
      .setContentIntent(opening(context, note, "open"))
    for ((action, label) in buttons[kind].orEmpty()) {
      val intent = if (action == "snooze") {
        PendingIntent.getBroadcast(
          context, (note.optString("id") + action).hashCode(),
          Intent(context, NoticeReceiver::class.java).setAction(SNOOZE).putExtra(EXTRA_NOTE, note.toString()),
          PendingIntent.FLAG_UPDATE_CURRENT or PendingIntent.FLAG_IMMUTABLE)
      } else {
        opening(context, note, action)
      }
      builder.addAction(0, label, intent)
    }
    try {
      NotificationManagerCompat.from(context).notify(number(note.optString("id")), builder.build())
    } catch (e: SecurityException) {
      // No permission to notify: nothing to show.
    }
  }

  fun withdraw(context: Context, id: String) {
    NotificationManagerCompat.from(context).cancel(number(id))
    cancelAlarm(context, id)
  }

  private fun alarm(context: Context, note: JSONObject): PendingIntent =
    PendingIntent.getBroadcast(
      context, number(note.optString("id")),
      Intent(context, NoticeReceiver::class.java).setAction(DUE).putExtra(EXTRA_NOTE, note.toString()),
      PendingIntent.FLAG_UPDATE_CURRENT or PendingIntent.FLAG_IMMUTABLE)

  private fun cancelAlarm(context: Context, id: String) {
    val intent = PendingIntent.getBroadcast(
      context, number(id), Intent(context, NoticeReceiver::class.java).setAction(DUE),
      PendingIntent.FLAG_NO_CREATE or PendingIntent.FLAG_IMMUTABLE) ?: return
    (context.getSystemService(Context.ALARM_SERVICE) as AlarmManager).cancel(intent)
    intent.cancel()
  }

  private fun arm(context: Context, note: JSONObject) {
    val at = note.optLong("at", 0)
    if (at <= System.currentTimeMillis()) {
      show(context, note)
      return
    }
    val alarms = context.getSystemService(Context.ALARM_SERVICE) as AlarmManager
    val exact = Build.VERSION.SDK_INT < 31 || alarms.canScheduleExactAlarms()
    if (exact) alarms.setExactAndAllowWhileIdle(AlarmManager.RTC_WAKEUP, at, alarm(context, note))
    else alarms.setAndAllowWhileIdle(AlarmManager.RTC_WAKEUP, at, alarm(context, note))
  }

  /// Replaces the scheduled reminders with `notes`.
  fun schedule(context: Context, notes: JSONArray) {
    val before = JSONObject(prefs(context).getString(SCHEDULED, "{}") ?: "{}")
    val now = JSONObject()
    for (i in 0 until notes.length()) {
      val note = notes.getJSONObject(i)
      now.put(note.getString("id"), note)
    }
    for (id in before.keys()) if (!now.has(id)) cancelAlarm(context, id)
    prefs(context).edit().putString(SCHEDULED, now.toString()).apply()
    for (id in now.keys()) arm(context, now.getJSONObject(id))
  }

  /// After a restart, Android has forgotten the alarms: set the ones still to come.
  fun rearm(context: Context) {
    val scheduled = JSONObject(prefs(context).getString(SCHEDULED, "{}") ?: "{}")
    for (id in scheduled.keys()) {
      val note = scheduled.getJSONObject(id)
      if (note.optLong("at", 0) > System.currentTimeMillis()) arm(context, note)
    }
  }

  fun snooze(context: Context, note: JSONObject) {
    NotificationManagerCompat.from(context).cancel(number(note.optString("id")))
    note.put("at", System.currentTimeMillis() + SNOOZE_MS)
    arm(context, note)
  }

  /// A tap that opened the app: kept until the UI takes it.
  fun clicked(context: Context, intent: Intent?) {
    val text = intent?.getStringExtra(EXTRA_NOTE) ?: return
    val action = intent.getStringExtra(EXTRA_ACTION) ?: "open"
    intent.removeExtra(EXTRA_NOTE)
    val note = JSONObject(text)
    NotificationManagerCompat.from(context).cancel(number(note.optString("id")))
    val clicks = JSONArray(prefs(context).getString(CLICKS, "[]") ?: "[]")
    clicks.put(JSONObject()
      .put("id", note.optString("id"))
      .put("kind", note.optString("kind"))
      .put("action", action)
      .put("data", note.optString("data")))
    prefs(context).edit().putString(CLICKS, clicks.toString()).apply()
  }

  fun takeClicks(context: Context): JSONArray {
    val clicks = JSONArray(prefs(context).getString(CLICKS, "[]") ?: "[]")
    prefs(context).edit().putString(CLICKS, "[]").apply()
    return clicks
  }
}

/// Alarms coming due, Snooze, and the phone restarting.
class NoticeReceiver : BroadcastReceiver() {
  override fun onReceive(context: Context, intent: Intent) {
    when (intent.action) {
      Notices.DUE -> intent.getStringExtra(Notices.EXTRA_NOTE)?.let { Notices.show(context, JSONObject(it)) }
      Notices.SNOOZE -> intent.getStringExtra(Notices.EXTRA_NOTE)?.let { Notices.snooze(context, JSONObject(it)) }
      Intent.ACTION_BOOT_COMPLETED, Intent.ACTION_MY_PACKAGE_REPLACED -> Notices.rearm(context)
    }
  }
}
