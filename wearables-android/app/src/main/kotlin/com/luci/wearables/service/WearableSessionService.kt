package com.luci.wearables.service

import android.app.Notification
import android.app.NotificationChannel
import android.app.NotificationManager
import android.app.PendingIntent
import android.content.Context
import android.content.Intent
import android.content.pm.ServiceInfo
import android.os.Build
import androidx.core.app.NotificationCompat
import androidx.core.app.ServiceCompat
import androidx.core.content.ContextCompat
import androidx.lifecycle.LifecycleService
import androidx.lifecycle.lifecycleScope
import com.luci.wearables.MainActivity
import com.luci.wearables.R
import com.luci.wearables.WearablesApp
import kotlinx.coroutines.flow.combine
import kotlinx.coroutines.flow.distinctUntilChanged
import kotlinx.coroutines.launch

/**
 * Keeps the process in the foreground while a board is connected, so telemetry keeps flowing with the screen off. It does
 * no I/O itself: the [WearableSession] owns the link. The notification shows the live rate and has a Disconnect action.
 */
class WearableSessionService : LifecycleService() {
    override fun onStartCommand(intent: Intent?, flags: Int, startId: Int): Int {
        super.onStartCommand(intent, flags, startId)
        val session = (application as WearablesApp).container.session
        if (intent?.action == ACTION_DISCONNECT) {
            session.disconnect("Disconnected from the notification")
            stopSelf()
            return START_NOT_STICKY
        }
        ensureChannel()
        ServiceCompat.startForeground(
            this,
            NOTIFICATION_ID,
            notification("Connecting…"),
            if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.Q) ServiceInfo.FOREGROUND_SERVICE_TYPE_CONNECTED_DEVICE else 0,
        )
        if (!started) {
            started = true
            lifecycleScope.launch {
                session.link.combine(session.telemetry) { link, telemetry ->
                    when (link) {
                        is LinkState.Connected -> "${link.label} · %.0f Hz · %d samples".format(telemetry.rateHz, telemetry.total)
                        else -> null
                    }
                }.distinctUntilChanged().collect { text ->
                    if (text == null) {
                        stopSelf()
                    } else {
                        getSystemService(NotificationManager::class.java).notify(NOTIFICATION_ID, notification(text))
                    }
                }
            }
        }
        return START_NOT_STICKY
    }

    private var started = false

    private fun ensureChannel() {
        val channel = NotificationChannel(CHANNEL_ID, getString(R.string.session_channel), NotificationManager.IMPORTANCE_LOW).apply {
            description = getString(R.string.session_channel_description)
            setShowBadge(false)
        }
        getSystemService(NotificationManager::class.java).createNotificationChannel(channel)
    }

    private fun notification(text: String): Notification {
        val open = PendingIntent.getActivity(
            this, 0, Intent(this, MainActivity::class.java).addFlags(Intent.FLAG_ACTIVITY_SINGLE_TOP),
            PendingIntent.FLAG_IMMUTABLE or PendingIntent.FLAG_UPDATE_CURRENT,
        )
        val disconnect = PendingIntent.getService(
            this, 1, Intent(this, WearableSessionService::class.java).setAction(ACTION_DISCONNECT),
            PendingIntent.FLAG_IMMUTABLE or PendingIntent.FLAG_UPDATE_CURRENT,
        )
        return NotificationCompat.Builder(this, CHANNEL_ID)
            .setSmallIcon(R.drawable.ic_stat_wearable)
            .setContentTitle("Wearable connected")
            .setContentText(text)
            .setOnlyAlertOnce(true)
            .setOngoing(true)
            .setContentIntent(open)
            .addAction(0, "Disconnect", disconnect)
            .setCategory(NotificationCompat.CATEGORY_SERVICE)
            .build()
    }

    companion object {
        private const val CHANNEL_ID = "wearable-session"
        private const val NOTIFICATION_ID = 41
        private const val ACTION_DISCONNECT = "com.luci.wearables.action.DISCONNECT"

        fun start(context: Context) {
            runCatching { ContextCompat.startForegroundService(context, Intent(context, WearableSessionService::class.java)) }
        }

        fun stop(context: Context) {
            context.stopService(Intent(context, WearableSessionService::class.java))
        }
    }
}
