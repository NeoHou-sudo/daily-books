package com.neo.dailybooks

import android.app.Notification
import android.app.NotificationChannel
import android.app.NotificationManager
import android.app.PendingIntent
import android.app.Service
import android.content.Context
import android.content.Intent
import android.os.Build
import android.os.IBinder

/// 听书时的前台服务：系统通知栏显示章节与「停止」按钮。
///
/// 通知走系统默认通知通道（id dailybooks_tts，重要性 LOW），锁屏可见。
class TtsForegroundService : Service() {
    companion object {
        const val CHANNEL_ID = "dailybooks_tts"
        const val NOTIFICATION_ID = 1001
        const val ACTION_START = "com.neo.dailybooks.TTS_START"
        const val ACTION_UPDATE = "com.neo.dailybooks.TTS_UPDATE"
        const val ACTION_STOP = "com.neo.dailybooks.TTS_STOP"
        const val EXTRA_TITLE = "title"
        const val EXTRA_TEXT = "text"

        fun ensureChannel(context: Context) {
            if (Build.VERSION.SDK_INT < Build.VERSION_CODES.O) return
            val manager = context.getSystemService(NotificationManager::class.java)
            if (manager.getNotificationChannel(CHANNEL_ID) != null) return
            val channel = NotificationChannel(
                CHANNEL_ID,
                "每日书单朗读",
                NotificationManager.IMPORTANCE_LOW,
            ).apply {
                description = "听书时显示播放控制与章节信息"
                setShowBadge(false)
            }
            manager.createNotificationChannel(channel)
        }

        fun start(context: Context, title: String, text: String) {
            ensureChannel(context)
            val intent = Intent(context, TtsForegroundService::class.java).apply {
                action = ACTION_START
                putExtra(EXTRA_TITLE, title)
                putExtra(EXTRA_TEXT, text)
            }
            if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.O) {
                context.startForegroundService(intent)
            } else {
                context.startService(intent)
            }
        }

        fun update(context: Context, title: String, text: String) {
            if (Build.VERSION.SDK_INT < Build.VERSION_CODES.O) return
            val intent = Intent(context, TtsForegroundService::class.java).apply {
                action = ACTION_UPDATE
                putExtra(EXTRA_TITLE, title)
                putExtra(EXTRA_TEXT, text)
            }
            context.startService(intent)
        }

        fun stop(context: Context) {
            context.stopService(Intent(context, TtsForegroundService::class.java))
        }
    }

    override fun onBind(intent: Intent?): IBinder? = null

    override fun onStartCommand(intent: Intent?, flags: Int, startId: Int): Int {
        if (intent == null || intent.action == ACTION_STOP) {
            stopForeground(STOP_FOREGROUND_REMOVE)
            stopSelf()
            return START_NOT_STICKY
        }
        val title = intent.getStringExtra(EXTRA_TITLE).orEmpty().ifEmpty { "每日书单" }
        val text = intent.getStringExtra(EXTRA_TEXT).orEmpty().ifEmpty { "正在朗读" }
        startForeground(NOTIFICATION_ID, buildNotification(title, text))
        return START_NOT_STICKY
    }

    private fun buildNotification(title: String, text: String): Notification {
        ensureChannel(this)
        val openIntent = Intent(this, MainActivity::class.java).apply {
            flags = Intent.FLAG_ACTIVITY_SINGLE_TOP or Intent.FLAG_ACTIVITY_CLEAR_TOP
        }
        val contentIntent = PendingIntent.getActivity(
            this,
            0,
            openIntent,
            PendingIntent.FLAG_UPDATE_CURRENT or PendingIntent.FLAG_IMMUTABLE,
        )
        val stopIntent = PendingIntent.getService(
            this,
            1,
            Intent(this, TtsForegroundService::class.java).setAction(ACTION_STOP),
            PendingIntent.FLAG_UPDATE_CURRENT or PendingIntent.FLAG_IMMUTABLE,
        )
        val builder = if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.O) {
            Notification.Builder(this, CHANNEL_ID)
        } else {
            @Suppress("DEPRECATION")
            Notification.Builder(this)
        }
        return builder
            .setSmallIcon(R.drawable.ic_stat_book)
            .setContentTitle(title)
            .setContentText(text)
            .setContentIntent(contentIntent)
            .addAction(
                Notification.Action.Builder(
                    R.drawable.ic_stat_book,
                    "停止",
                    stopIntent,
                ).build(),
            )
            .setOngoing(true)
            .setOnlyAlertOnce(true)
            .setCategory(Notification.CATEGORY_TRANSPORT)
            .build()
    }
}
