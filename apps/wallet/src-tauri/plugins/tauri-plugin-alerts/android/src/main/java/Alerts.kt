package io.btcsessions.alerts

import android.app.AlarmManager
import android.app.NotificationChannel
import android.app.NotificationManager
import android.app.PendingIntent
import android.content.Context
import android.content.Intent
import android.os.Build
import android.util.Log
import org.json.JSONObject
import java.util.TimeZone
import androidx.core.app.NotificationCompat
import androidx.core.app.NotificationManagerCompat
import androidx.core.content.ContextCompat

private const val TAG = "SessionsAlerts"

const val CHANNEL_PAYMENTS = "payments"
const val CHANNEL_WATCH = "watch"

/** Reminders waiting for their time, and the ones already shown (see [Alerts.schedule]). */
private const val PREFS = "sessions_alerts"
private const val PREFIX_DUE = "due:"
private const val PREFIX_FIRED = "fired:"
const val ACTION_DUE = "io.btcsessions.alerts.DUE"
const val EXTRA_KEY = "key"

/**
 * Called from Rust through JNI with the application context, so it works
 * whether or not the app's screen exists. Keep the method names and
 * signatures in step with `src/lib.rs`.
 */
object Alerts {
    /** The app's screen is showing (set by [AlertsPlugin]'s lifecycle hooks). */
    @Volatile
    @JvmStatic
    var foreground: Boolean = false

    @JvmStatic
    fun inForeground(): Boolean = foreground

    fun channels(ctx: Context) {
        if (Build.VERSION.SDK_INT < Build.VERSION_CODES.O) return
        val nm = ctx.getSystemService(NotificationManager::class.java) ?: return
        nm.createNotificationChannel(
            NotificationChannel(CHANNEL_PAYMENTS, "Payments", NotificationManager.IMPORTANCE_HIGH).apply {
                description = "When a payment arrives or confirms"
                enableVibration(true)
            }
        )
        nm.createNotificationChannel(
            NotificationChannel(CHANNEL_WATCH, "Watching for payments", NotificationManager.IMPORTANCE_MIN).apply {
                description = "Shown while the wallet watches for payments with the app closed"
                setShowBadge(false)
            }
        )
    }

    /** Opens the app (or brings it back) when a notification is tapped. */
    fun openApp(ctx: Context, request: Int): PendingIntent? {
        val launch = ctx.packageManager.getLaunchIntentForPackage(ctx.packageName) ?: return null
        launch.addFlags(Intent.FLAG_ACTIVITY_NEW_TASK or Intent.FLAG_ACTIVITY_SINGLE_TOP)
        return PendingIntent.getActivity(
            ctx, request, launch, PendingIntent.FLAG_UPDATE_CURRENT or PendingIntent.FLAG_IMMUTABLE
        )
    }

    /**
     * A payment notification, unless the app is on screen. Same [key] replaces
     * the earlier one. The lock screen shows [publicTitle] (no amounts).
     */
    @JvmStatic
    fun post(ctx: Context, key: String, title: String, body: String, publicTitle: String): Boolean {
        if (foreground) return false
        return try {
            if (!NotificationManagerCompat.from(ctx).areNotificationsEnabled()) return false
            channels(ctx)
            val tap = openApp(ctx, key.hashCode())
            val public = NotificationCompat.Builder(ctx, CHANNEL_PAYMENTS)
                .setSmallIcon(R.drawable.ic_stat_payment)
                .setContentTitle(publicTitle)
                .setContentIntent(tap)
                .build()
            val n = NotificationCompat.Builder(ctx, CHANNEL_PAYMENTS)
                .setSmallIcon(R.drawable.ic_stat_payment)
                .setContentTitle(title)
                .setContentText(body)
                .setCategory(NotificationCompat.CATEGORY_STATUS)
                .setPriority(NotificationCompat.PRIORITY_HIGH)
                .setVisibility(NotificationCompat.VISIBILITY_PRIVATE)
                .setPublicVersion(public)
                .setAutoCancel(true)
                .setContentIntent(tap)
                .build()
            NotificationManagerCompat.from(ctx).notify(key, 1, n)
            true
        } catch (e: SecurityException) {
            Log.w(TAG, "post: no permission")
            false
        } catch (e: Exception) {
            Log.w(TAG, "post failed", e)
            false
        }
    }

    /**
     * The phone's own UTC offset right now, in minutes. The web view carries
     * its own time zone rules, which can disagree with the phone's clock.
     */
    @JvmStatic
    fun utcOffsetMinutes(): Int = TimeZone.getDefault().getOffset(System.currentTimeMillis()) / 60000

    private fun alarmIntent(ctx: Context, key: String, flags: Int): PendingIntent? {
        val i = Intent(ctx, DueReceiver::class.java).setAction(ACTION_DUE).putExtra(EXTRA_KEY, key)
        // The data makes each key its own PendingIntent.
        i.data = android.net.Uri.parse("sessions-alert:" + android.net.Uri.encode(key))
        return PendingIntent.getBroadcast(ctx, 0, i, flags or PendingIntent.FLAG_IMMUTABLE)
    }

    private fun arm(ctx: Context, key: String, atMillis: Long) {
        val am = ctx.getSystemService(Context.ALARM_SERVICE) as? AlarmManager ?: return
        val pi = alarmIntent(ctx, key, PendingIntent.FLAG_UPDATE_CURRENT) ?: return
        // Inexact on purpose: needs no permission, and "about" is what the
        // reminder says. Android may deliver it some minutes late.
        am.setAndAllowWhileIdle(AlarmManager.RTC_WAKEUP, atMillis, pi)
    }

    /**
     * A reminder the phone shows by itself at [atMillis], whether or not the
     * app is running then. Same [key] replaces the earlier one. Kept so it
     * can be set again after the phone restarts.
     */
    @JvmStatic
    fun schedule(ctx: Context, key: String, title: String, body: String, publicTitle: String, atMillis: Long) {
        try {
            val o = JSONObject()
            o.put("title", title)
            o.put("body", body)
            o.put("public", publicTitle)
            o.put("at", atMillis)
            ctx.getSharedPreferences(PREFS, Context.MODE_PRIVATE).edit().putString(PREFIX_DUE + key, o.toString()).apply()
            arm(ctx, key, atMillis)
        } catch (e: Exception) {
            Log.w(TAG, "schedule failed", e)
        }
    }

    /** Forget every waiting reminder whose key starts with [prefix]. */
    @JvmStatic
    fun cancelPrefix(ctx: Context, prefix: String) {
        try {
            val prefs = ctx.getSharedPreferences(PREFS, Context.MODE_PRIVATE)
            val am = ctx.getSystemService(Context.ALARM_SERVICE) as? AlarmManager
            val edit = prefs.edit()
            for (name in prefs.all.keys.toList()) {
                if (!name.startsWith(PREFIX_DUE + prefix)) continue
                val key = name.substring(PREFIX_DUE.length)
                alarmIntent(ctx, key, PendingIntent.FLAG_NO_CREATE)?.let { am?.cancel(it); it.cancel() }
                edit.remove(name)
            }
            edit.apply()
        } catch (e: Exception) {
            Log.w(TAG, "cancelPrefix failed", e)
        }
    }

    /** A scheduled reminder with this key has been shown by the phone. */
    @JvmStatic
    fun wasFired(ctx: Context, key: String): Boolean =
        try {
            ctx.getSharedPreferences(PREFS, Context.MODE_PRIVATE).contains(PREFIX_FIRED + key)
        } catch (e: Exception) {
            false
        }

    /** A reminder's time has come: show it (unless the app is on screen, which shows its own). */
    fun due(ctx: Context, key: String) {
        val prefs = ctx.getSharedPreferences(PREFS, Context.MODE_PRIVATE)
        val raw = prefs.getString(PREFIX_DUE + key, null) ?: return
        val edit = prefs.edit().remove(PREFIX_DUE + key)
        try {
            val o = JSONObject(raw)
            if (post(ctx, key, o.optString("title"), o.optString("body"), o.optString("public"))) {
                edit.putLong(PREFIX_FIRED + key, System.currentTimeMillis())
            }
        } catch (e: Exception) {
            Log.w(TAG, "due failed", e)
        }
        // Keep the list of shown reminders short.
        val fired = prefs.all.filter { it.key.startsWith(PREFIX_FIRED) }
        if (fired.size > 200) {
            fired.entries.sortedBy { (it.value as? Long) ?: 0L }.take(fired.size - 200).forEach { edit.remove(it.key) }
        }
        edit.apply()
    }

    /** After a restart Android has dropped the alarms: set them again. */
    fun rearm(ctx: Context) {
        try {
            val prefs = ctx.getSharedPreferences(PREFS, Context.MODE_PRIVATE)
            for ((name, value) in prefs.all) {
                if (!name.startsWith(PREFIX_DUE)) continue
                val at = JSONObject(value as? String ?: continue).optLong("at")
                arm(ctx, name.substring(PREFIX_DUE.length), maxOf(at, System.currentTimeMillis() + 5000))
            }
        } catch (e: Exception) {
            Log.w(TAG, "rearm failed", e)
        }
    }

    @JvmStatic
    fun startWatch(ctx: Context) {
        try {
            val intent = Intent(ctx, WatchService::class.java)
            ContextCompat.startForegroundService(ctx, intent)
        } catch (e: Exception) {
            // ForegroundServiceStartNotAllowedException when in the background:
            // the next time the app is opened tries again.
            Log.w(TAG, "startWatch failed: ${e.javaClass.simpleName}: ${e.message}")
        }
    }

    @JvmStatic
    fun stopWatch(ctx: Context) {
        try {
            ctx.stopService(Intent(ctx, WatchService::class.java))
        } catch (e: Exception) {
            Log.w(TAG, "stopWatch failed", e)
        }
    }
}
