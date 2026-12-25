// SPDX-License-Identifier: AGPL-3.0-or-later

package app.drusite.plugin

import android.app.AlarmManager
import android.app.NotificationChannel
import android.app.NotificationManager
import android.app.PendingIntent
import android.content.BroadcastReceiver
import android.content.Context
import android.content.Intent
import android.net.Uri
import android.os.Build
import androidx.core.app.NotificationCompat
import androidx.core.app.NotificationManagerCompat
import java.security.MessageDigest
import java.security.SecureRandom
import org.json.JSONArray
import org.json.JSONException
import org.json.JSONObject

/// Notifications (crates/tauri-plugin-drusite/src/notify.rs): meeting reminders, scheduled with
/// AlarmManager ahead of time so they come with the app closed (exact when Drusite may set exact
/// alarms, else within Android's window), and requests from new devices, shown at once. No push
/// service. A tap opens the app with what was tapped; the UI takes it (`takeClicks`). Snooze
/// sets the alarm again without opening the app. Alarms are set again after a restart.
///
/// The app's activity can be opened by any other app, and by a link in a web page, with whatever
/// extras they like. So a tap carries a secret only this install knows (`SEAL`), and one without
/// it opens the app and does nothing else: no one else can start a recording.
internal object Notices {
  private const val PREFS = "app.drusite.notices"
  private const val SCHEDULED = "scheduled"
  private const val CLICKS = "clicks"
  private const val SEAL = "seal"
  const val MEETINGS = "meetings"
  const val APPROVALS = "approvals"
  const val DUE = "app.drusite.NOTE_DUE"
  const val SNOOZE = "app.drusite.NOTE_SNOOZE"
  const val EXTRA_NOTE = "drusite.note"
  const val EXTRA_ACTION = "drusite.action"
  private const val EXTRA_SEAL = "drusite.seal"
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

  /// The secret a tap carries: random, made on first use, kept in the app's own preferences.
  @Synchronized
  private fun seal(context: Context): String {
    prefs(context).getString(SEAL, null)?.let { return it }
    val made = hex(ByteArray(32).also { SecureRandom().nextBytes(it) })
    // On disk before it's given out: a notification outlives the app.
    prefs(context).edit().putString(SEAL, made).commit()
    return made
  }

  private fun hex(bytes: ByteArray) = bytes.joinToString("") { "%02x".format(it) }

  /// One name for a notification and what's done with it. An event's ID comes from its calendar,
  /// so whoever sends an invitation may choose it: a 32-bit hash could be made to match another's,
  /// and one reminder's button would do what another's says.
  private fun name(id: String, action: String) =
    hex(MessageDigest.getInstance("SHA-256").digest("$action\n$id".toByteArray()))

  /// The notification's tag; its number is always 0.
  private fun tag(id: String) = name(id, "show")

  /// What sets an intent apart from another notification's or button's. Android compares an
  /// intent's data, not its extras, to tell whether two pending intents are the same.
  private fun mark(id: String, action: String): Uri =
    Uri.fromParts("app.drusite.notice", name(id, action), null)

  private fun cancelShown(context: Context, id: String) =
    NotificationManagerCompat.from(context).cancel(tag(id), 0)

  /// Opens the app with what was tapped: the notification (`open`) or one of its buttons.
  private fun opening(context: Context, note: JSONObject, action: String): PendingIntent? {
    val launch = context.packageManager.getLaunchIntentForPackage(context.packageName) ?: return null
    launch.addFlags(Intent.FLAG_ACTIVITY_SINGLE_TOP or Intent.FLAG_ACTIVITY_CLEAR_TOP)
      .setData(mark(note.optString("id"), action))
      .putExtra(EXTRA_NOTE, note.toString())
      .putExtra(EXTRA_ACTION, action)
      .putExtra(EXTRA_SEAL, seal(context))
    return PendingIntent.getActivity(
      context, 0, launch, PendingIntent.FLAG_UPDATE_CURRENT or PendingIntent.FLAG_IMMUTABLE)
  }

  /// An intent for `NoticeReceiver`: an alarm coming due, or Snooze.
  private fun receiving(context: Context, id: String, action: String) =
    Intent(context, NoticeReceiver::class.java).setAction(action).setData(mark(id, action))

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
          context, 0,
          receiving(context, note.optString("id"), SNOOZE).putExtra(EXTRA_NOTE, note.toString()),
          PendingIntent.FLAG_UPDATE_CURRENT or PendingIntent.FLAG_IMMUTABLE)
      } else {
        opening(context, note, action)
      }
      builder.addAction(0, label, intent)
    }
    try {
      NotificationManagerCompat.from(context).notify(tag(note.optString("id")), 0, builder.build())
    } catch (e: SecurityException) {
      // No permission to notify: nothing to show.
    }
  }

  fun withdraw(context: Context, id: String) {
    cancelShown(context, id)
    cancelAlarm(context, id)
  }

  private fun alarm(context: Context, note: JSONObject): PendingIntent =
    PendingIntent.getBroadcast(
      context, 0,
      receiving(context, note.optString("id"), DUE).putExtra(EXTRA_NOTE, note.toString()),
      PendingIntent.FLAG_UPDATE_CURRENT or PendingIntent.FLAG_IMMUTABLE)

  private fun cancelAlarm(context: Context, id: String) {
    cancelAlarm(context, 0, receiving(context, id, DUE))
    // Up to 0.13, an alarm was told apart by its ID's hash alone, and an update leaves it set.
    cancelAlarm(context, id.hashCode(), Intent(context, NoticeReceiver::class.java).setAction(DUE))
  }

  private fun cancelAlarm(context: Context, code: Int, due: Intent) {
    val intent = PendingIntent.getBroadcast(
      context, code, due, PendingIntent.FLAG_NO_CREATE or PendingIntent.FLAG_IMMUTABLE) ?: return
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

  /// After a restart, Android has forgotten the alarms; after an update, they're the last
  /// version's. Sets the ones still to come.
  fun rearm(context: Context) {
    val scheduled = JSONObject(prefs(context).getString(SCHEDULED, "{}") ?: "{}")
    for (id in scheduled.keys()) {
      val note = scheduled.getJSONObject(id)
      if (note.optLong("at", 0) <= System.currentTimeMillis()) continue
      cancelAlarm(context, id)
      arm(context, note)
    }
  }

  fun snooze(context: Context, note: JSONObject) {
    cancelShown(context, note.optString("id"))
    note.put("at", System.currentTimeMillis() + SNOOZE_MS)
    arm(context, note)
  }

  /// A tap that opened the app: kept until the UI takes it. Only one of Drusite's own
  /// notifications counts: anything else that opens the app with these extras is ignored.
  fun clicked(context: Context, intent: Intent?) {
    if (intent == null) return
    val note: JSONObject
    val action: String
    try {
      val text = intent.getStringExtra(EXTRA_NOTE) ?: return
      val sealed = intent.getStringExtra(EXTRA_SEAL) ?: ""
      action = intent.getStringExtra(EXTRA_ACTION) ?: "open"
      intent.removeExtra(EXTRA_NOTE)
      if (!MessageDigest.isEqual(sealed.toByteArray(), seal(context).toByteArray())) return
      note = JSONObject(text)
    } catch (e: JSONException) {
      return
    } catch (e: RuntimeException) {
      // Extras another app made that can't even be read.
      return
    }
    cancelShown(context, note.optString("id"))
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
