package com.neo.dailybooks

import android.app.Notification
import android.app.NotificationChannel
import android.app.NotificationManager
import android.app.PendingIntent
import android.app.Service
import android.content.Context
import android.content.Intent
import android.content.pm.ServiceInfo
import android.os.Build
import android.os.IBinder

/// 后台下载时的前台服务：通知栏显示下载进度（「正在下载《书名》· 第 2 / 5 本」）。
///
/// 通知走独立通知通道（id dailybooks_download，重要性 LOW），点击打开 App。
/// 类型 `dataSync`（Android 14+ 需在 Manifest 声明 `FOREGROUND_SERVICE_DATA_SYNC`）。
/// Dart 侧通过 MethodChannel `dailybooks/download` 调 `show` / `update` / `hide`，
/// 下载结束 / 失败后撤掉通知。
class DownloadForegroundService : Service() {
    companion object {
        const val CHANNEL_ID = "dailybooks_download"
        const val NOTIFICATION_ID = 1002
        const val ACTION_SHOW = "com.neo.dailybooks.DOWNLOAD_SHOW"
        const val ACTION_UPDATE = "com.neo.dailybooks.DOWNLOAD_UPDATE"
        const val EXTRA_TITLE = "title"
        const val EXTRA_TEXT = "text"

        fun ensureChannel(context: Context) {
            if (Build.VERSION.SDK_INT < Build.VERSION_CODES.O) return
            val manager = context.getSystemService(NotificationManager::class.java)
            if (manager.getNotificationChannel(CHANNEL_ID) != null) return
            val channel = NotificationChannel(
                CHANNEL_ID,
                "每日书单下载",
                NotificationManager.IMPORTANCE_LOW,
            ).apply {
                description = "后台下载书籍时显示进度"
                setShowBadge(false)
            }
            manager.createNotificationChannel(channel)
        }

        fun show(context: Context, title: String, text: String) {
            ensureChannel(context)
            val intent = Intent(context, DownloadForegroundService::class.java).apply {
                action = ACTION_SHOW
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
            val intent = Intent(context, DownloadForegroundService::class.java).apply {
                action = ACTION_UPDATE
                putExtra(EXTRA_TITLE, title)
                putExtra(EXTRA_TEXT, text)
            }
            context.startService(intent)
        }

        fun hide(context: Context) {
            context.stopService(Intent(context, DownloadForegroundService::class.java))
        }
    }

    private var title: String = "每日书单"
    private var text: String = "正在下载"

    override fun onBind(intent: Intent?): IBinder? = null

    override fun onStartCommand(intent: Intent?, flags: Int, startId: Int): Int {
        if (intent == null) {
            shutdown()
            return START_NOT_STICKY
        }
        title = intent.getStringExtra(EXTRA_TITLE).orEmpty().ifEmpty { "每日书单" }
        text = intent.getStringExtra(EXTRA_TEXT).orEmpty().ifEmpty { "正在下载" }
        val notification = buildNotification()
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.Q) {
            startForeground(
                NOTIFICATION_ID,
                notification,
                ServiceInfo.FOREGROUND_SERVICE_TYPE_DATA_SYNC,
            )
        } else {
            startForeground(NOTIFICATION_ID, notification)
        }
        return START_NOT_STICKY
    }

    private fun buildNotification(): Notification {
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
            .setOngoing(true)
            .setOnlyAlertOnce(true)
            .setCategory(Notification.CATEGORY_PROGRESS)
            .build()
    }

    private fun shutdown() {
        // STOP_FOREGROUND_REMOVE 是 API 24+；低版本用带参数的重载同样可用。
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.N) {
            stopForeground(STOP_FOREGROUND_REMOVE)
        } else {
            stopForeground(true)
        }
        stopSelf()
    }
}
