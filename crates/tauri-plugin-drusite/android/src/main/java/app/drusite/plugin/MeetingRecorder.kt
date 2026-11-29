// SPDX-License-Identifier: AGPL-3.0-or-later

package app.drusite.plugin

import android.app.Notification
import android.app.NotificationChannel
import android.app.NotificationManager
import android.app.PendingIntent
import android.app.Service
import android.content.Context
import android.content.Intent
import android.content.pm.ServiceInfo
import android.media.AudioManager
import android.media.MediaRecorder
import android.os.Build
import android.os.IBinder
import android.os.SystemClock
import androidx.core.app.NotificationCompat
import androidx.core.app.ServiceCompat
import androidx.core.content.ContextCompat
import java.io.File

/// Recording a meeting natively, so it goes on with the screen locked or the app in the
/// background: MediaRecorder writing AAC, kept alive by a foreground service of the microphone
/// type, whose notification says "Recording meeting · 12:04" with a Stop button.
///
/// The file is ADTS (an `.aac` stream of frames) rather than MP4, whose index is only written
/// at the end: if the app is killed partway, the file still holds everything up to then.
///
/// The recording lives here, outside the activity, so it survives the activity going away; the
/// plugin asks it how things are.
object MeetingRecorder {
  private var recorder: MediaRecorder? = null
  var path: String? = null
    private set
  /// Milliseconds recorded before the current stretch.
  private var before = 0L
  /// When the current stretch started (elapsed realtime); null while paused.
  private var since: Long? = null
  /// Stopped from the notification: the path and seconds, waiting for the app to take them.
  var stoppedOutside: Pair<String, Double>? = null
    private set
  var problem: String? = null
    private set

  val recording: Boolean
    @Synchronized get() = recorder != null

  val paused: Boolean
    @Synchronized get() = recorder != null && since == null

  val seconds: Double
    @Synchronized get() =
      (before + (since?.let { SystemClock.elapsedRealtime() - it } ?: 0L)) / 1000.0

  /// When the clock would have started, for the notification's chronometer.
  val clockStart: Long
    @Synchronized get() = System.currentTimeMillis() - (seconds * 1000).toLong()

  @Synchronized
  fun start(context: Context, path: String) {
    if (recorder != null) throw IllegalStateException("A meeting is already being recorded. Stop it first.")
    File(path).parentFile?.mkdirs()
    @Suppress("DEPRECATION")
    val r = if (Build.VERSION.SDK_INT >= 31) MediaRecorder(context) else MediaRecorder()
    try {
      r.setAudioSource(MediaRecorder.AudioSource.MIC)
      r.setOutputFormat(MediaRecorder.OutputFormat.AAC_ADTS)
      r.setAudioEncoder(MediaRecorder.AudioEncoder.AAC)
      // Mono speech: 16 kHz AAC at 32 kbit/s, about 15 MB an hour.
      r.setAudioChannels(1)
      r.setAudioSamplingRate(16_000)
      r.setAudioEncodingBitRate(32_000)
      r.setOutputFile(path)
      r.setOnErrorListener { _, what, _ ->
        problem = "The recording stopped writing (error $what). What was recorded before is kept."
      }
      r.prepare()
      r.start()
    } catch (e: Exception) {
      r.release()
      File(path).delete()
      throw IllegalStateException(
        if (e is java.io.IOException) {
          "The recording's file couldn't be made: ${e.message}"
        } else {
          "The microphone couldn't start: another app may be using it."
        })
    }
    recorder = r
    this.path = path
    before = 0
    since = SystemClock.elapsedRealtime()
    stoppedOutside = null
    problem = null
    ContextCompat.startForegroundService(context, Intent(context, MeetingRecorderService::class.java))
  }

  /// How loud it is now, 0 to 1.
  @Synchronized
  fun level(): Double {
    val r = recorder ?: return 0.0
    if (since == null) return 0.0
    // The peak since the last call, of 32767: about 6x the RMS the other platforms report.
    return try {
      minOf(1.0, r.maxAmplitude / 32767.0 * 1.5)
    } catch (e: Exception) {
      0.0
    }
  }

  @Synchronized
  fun pause(context: Context) {
    val r = recorder ?: return
    val started = since ?: return
    r.pause()
    before += SystemClock.elapsedRealtime() - started
    since = null
    MeetingRecorderService.update(context)
  }

  @Synchronized
  fun resume(context: Context) {
    val r = recorder ?: return
    if (since != null) return
    r.resume()
    since = SystemClock.elapsedRealtime()
    MeetingRecorderService.update(context)
  }

  /// Stops and finishes the file; the path and seconds.
  @Synchronized
  fun stop(context: Context): Pair<String, Double>? {
    stoppedOutside?.let {
      stoppedOutside = null
      return it
    }
    val r = recorder ?: return null
    val total = seconds
    try {
      r.stop()
    } catch (e: RuntimeException) {
      // Nothing was recorded yet: the file is still a valid (short) stream, or empty.
    }
    r.release()
    recorder = null
    since = null
    context.stopService(Intent(context, MeetingRecorderService::class.java))
    return path?.let { it to total }
  }

  /// The notification's Stop: finished here, then handed to the app when it next asks.
  @Synchronized
  fun stopFromNotification(context: Context) {
    val finished = stop(context) ?: return
    stoppedOutside = finished
  }

  @Synchronized
  fun discard(context: Context) {
    val finished = stop(context)
    stoppedOutside = null
    finished?.first?.let { File(it).delete() }
  }
}

/// Keeps the app alive while a meeting records, and shows that it is.
class MeetingRecorderService : Service() {
  companion object {
    private const val CHANNEL = "meetings"
    private const val ID = 4107
    private const val STOP = "app.drusite.plugin.STOP_RECORDING"
    private const val UPDATE = "app.drusite.plugin.UPDATE_RECORDING"

    /// Redraws the notification (paused, or recording again).
    fun update(context: Context) {
      if (!MeetingRecorder.recording) return
      context.startService(Intent(context, MeetingRecorderService::class.java).setAction(UPDATE))
    }
  }

  override fun onBind(intent: Intent?): IBinder? = null

  override fun onStartCommand(intent: Intent?, flags: Int, startId: Int): Int {
    if (intent?.action == STOP) {
      MeetingRecorder.stopFromNotification(this)
      return START_NOT_STICKY
    }
    if (!MeetingRecorder.recording) {
      stopSelf()
      return START_NOT_STICKY
    }
    val type = if (Build.VERSION.SDK_INT >= 30) ServiceInfo.FOREGROUND_SERVICE_TYPE_MICROPHONE else 0
    ServiceCompat.startForeground(this, ID, notification(), type)
    return START_NOT_STICKY
  }

  private fun notification(): Notification {
    val manager = getSystemService(Context.NOTIFICATION_SERVICE) as NotificationManager
    if (Build.VERSION.SDK_INT >= 26 && manager.getNotificationChannel(CHANNEL) == null) {
      manager.createNotificationChannel(
        NotificationChannel(CHANNEL, "Recording meetings", NotificationManager.IMPORTANCE_LOW).apply {
          description = "Shows while Drusite records a meeting."
          setShowBadge(false)
        })
    }
    val flags = PendingIntent.FLAG_UPDATE_CURRENT or PendingIntent.FLAG_IMMUTABLE
    val open = packageManager.getLaunchIntentForPackage(packageName)?.let {
      PendingIntent.getActivity(this, 0, it, flags)
    }
    val stop = PendingIntent.getService(
      this, 1, Intent(this, MeetingRecorderService::class.java).setAction(STOP), flags)
    val paused = MeetingRecorder.paused
    return NotificationCompat.Builder(this, CHANNEL)
      .setSmallIcon(applicationInfo.icon)
      .setContentTitle(if (paused) "Recording meeting · Paused" else "Recording meeting")
      // The chronometer shows the time beside the title: "Recording meeting · 12:04".
      .setUsesChronometer(!paused)
      .setShowWhen(!paused)
      .setWhen(MeetingRecorder.clockStart)
      .setOngoing(true)
      .setOnlyAlertOnce(true)
      .setCategory(NotificationCompat.CATEGORY_SERVICE)
      .setForegroundServiceBehavior(NotificationCompat.FOREGROUND_SERVICE_IMMEDIATE)
      .setContentIntent(open)
      .addAction(0, "Stop", stop)
      .build()
  }

  override fun onDestroy() {
    ServiceCompat.stopForeground(this, ServiceCompat.STOP_FOREGROUND_REMOVE)
    super.onDestroy()
  }
}

/// The microphone's name, for "No sound from …".
internal fun microphoneName(context: Context): String {
  if (Build.VERSION.SDK_INT >= 23) {
    val audio = context.getSystemService(Context.AUDIO_SERVICE) as AudioManager
    val input = audio.getDevices(AudioManager.GET_DEVICES_INPUTS).firstOrNull {
      it.type == android.media.AudioDeviceInfo.TYPE_BLUETOOTH_SCO ||
        it.type == android.media.AudioDeviceInfo.TYPE_WIRED_HEADSET ||
        it.type == android.media.AudioDeviceInfo.TYPE_USB_HEADSET
    }
    if (input != null) return input.productName.toString()
  }
  return "the microphone"
}
