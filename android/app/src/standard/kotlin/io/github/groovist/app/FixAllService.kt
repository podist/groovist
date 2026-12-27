// SPDX-License-Identifier: MIT
package io.github.groovist.app

import android.Manifest
import android.app.NotificationChannel
import android.app.NotificationManager
import android.app.PendingIntent
import android.app.Service
import android.content.Context
import android.content.Intent
import android.content.pm.PackageManager
import android.content.pm.ServiceInfo
import android.os.Build
import android.os.IBinder
import android.util.Log
import androidx.core.app.NotificationCompat
import io.github.groovist.app.core.App
import io.github.groovist.app.core.FixAllState
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.Job
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.cancel
import kotlinx.coroutines.delay
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext

/** The permission to ask for before showing the run's notification, if it isn't granted yet. */
internal fun fixAllPermission(context: Context): String? =
    if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.TIRAMISU &&
        context.checkSelfPermission(Manifest.permission.POST_NOTIFICATIONS) != PackageManager.PERMISSION_GRANTED
    ) {
        Manifest.permission.POST_NOTIFICATIONS
    } else {
        null
    }

/** Shows a running `update all album info` (MET-6) as a notification with its progress. */
internal fun showFixAllProgress(context: Context) {
    if ((context.applicationContext as GroovistApplication).core == null) return
    try {
        context.startForegroundService(Intent(context, FixAllService::class.java))
    } catch (e: IllegalStateException) {
        // Only started from the screen, in the foreground; the run goes on without it.
        Log.w("groovist", "no progress notification", e)
    }
}

/**
 * Keeps the app alive while `update all album info` runs (it runs in the core, on its own
 * thread) by being a foreground service, whose notification shows how far it has got. It
 * goes when the run ends, however it ends.
 */
class FixAllService : Service() {
    // Main: the end of a run is seen and acted on without a gap a new start could fall into.
    private val scope = CoroutineScope(SupervisorJob() + Dispatchers.Main)
    private var watch: Job? = null

    override fun onBind(intent: Intent?): IBinder? = null

    override fun onStartCommand(
        intent: Intent?,
        flags: Int,
        startId: Int,
    ): Int {
        val core = (application as GroovistApplication).core
        channel()
        // Foreground first, as startForegroundService requires, even to stop at once.
        try {
            startForeground(ID, notification(core?.fixAllState()), ServiceInfo.FOREGROUND_SERVICE_TYPE_DATA_SYNC)
        } catch (e: IllegalStateException) {
            // Not allowed now (Android 15's data sync limit, say): the run goes on without it.
            Log.w("groovist", "no progress notification", e)
            stopSelf()
            return START_NOT_STICKY
        }
        if (core == null) {
            stopForeground(STOP_FOREGROUND_REMOVE)
            stopSelf()
            return START_NOT_STICKY
        }
        // A fresh watcher for each start: an old one that just read "not running" mustn't
        // stop the service under a new run.
        watch?.cancel()
        watch = scope.launch { follow(core) }
        return START_NOT_STICKY
    }

    private suspend fun follow(core: App) {
        val manager = getSystemService(NotificationManager::class.java)
        while (true) {
            val state = withContext(Dispatchers.IO) { core.fixAllState() }
            if (!state.running) break
            manager.notify(ID, notification(state))
            delay(POLL_MS)
        }
        stopForeground(STOP_FOREGROUND_REMOVE)
        stopSelf()
    }

    /** Android 15's daily limit for data sync: the notification goes, the run keeps going while it can. */
    override fun onTimeout(
        startId: Int,
        fgsType: Int,
    ) {
        stopForeground(STOP_FOREGROUND_REMOVE)
        stopSelf()
    }

    override fun onDestroy() {
        scope.cancel()
        super.onDestroy()
    }

    private fun channel() {
        getSystemService(NotificationManager::class.java).createNotificationChannel(
            NotificationChannel(CHANNEL, getString(R.string.fix_all_channel), NotificationManager.IMPORTANCE_LOW),
        )
    }

    private fun notification(state: FixAllState?): android.app.Notification {
        val total = state?.total?.toInt() ?: 0
        val looked = state?.lookedAt?.toInt() ?: 0
        val open =
            packageManager.getLaunchIntentForPackage(packageName)?.let {
                PendingIntent.getActivity(this, 0, it, PendingIntent.FLAG_IMMUTABLE)
            }
        return NotificationCompat
            .Builder(this, CHANNEL)
            .setSmallIcon(R.drawable.ic_notification)
            .setContentTitle(getString(R.string.fix_all_notification))
            .setContentText(resources.getQuantityString(R.plurals.fix_all_notification_progress, total, looked, total))
            .setProgress(total, looked, total == 0)
            .setOngoing(true)
            .setOnlyAlertOnce(true)
            .setSilent(true)
            .setContentIntent(open)
            .setForegroundServiceBehavior(NotificationCompat.FOREGROUND_SERVICE_IMMEDIATE)
            .build()
    }

    private companion object {
        const val ID = 2
        const val CHANNEL = "fix_all"
        const val POLL_MS = 1000L
    }
}
