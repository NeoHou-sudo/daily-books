package com.neo.dailybooks

import android.app.Notification
import android.app.NotificationChannel
import android.app.NotificationManager
import android.app.PendingIntent
import android.app.Service
import android.content.Context
import android.content.Intent
import android.media.session.MediaSession
import android.media.session.PlaybackState
import android.os.Build
import android.os.IBinder

/// 听书时的前台服务：系统通知栏显示章节 + 四个播放控制按钮。
///
/// 通知走系统默认通知通道（id dailybooks_tts，重要性 LOW），锁屏可见。
///
/// 播放控制走系统 `android.media.session.MediaSession`（不引 androidx.media 依赖）：
/// - 「上一章 / 播放暂停 / 下一章 / 停止」四个动作，锁屏与通知栏都能点；
/// - MediaSession 的 MediaButtonReceiver 让蓝牙耳机硬件键也能控制；
/// - 通知用 `Notification.MediaStyle` 把四个按钮挂到系统媒体样式上；
/// - 点击通知主体打开 App。
///
/// 按钮点击通过 [MethodChannel] `dailybooks/tts_control` 调 Dart 侧
/// （`pause` / `resume` / `next` / `prev` / `stop`），Dart 由 `TtsService` 处理。
class TtsForegroundService : Service() {
    companion object {
        const val CHANNEL_ID = "dailybooks_tts"
        const val NOTIFICATION_ID = 1001
        const val ACTION_START = "com.neo.dailybooks.TTS_START"
        const val ACTION_UPDATE = "com.neo.dailybooks.TTS_UPDATE"
        const val ACTION_STOP = "com.neo.dailybooks.TTS_STOP"
        const val ACTION_PREV = "com.neo.dailybooks.TTS_PREV"
        const val ACTION_PLAY_PAUSE = "com.neo.dailybooks.TTS_PLAY_PAUSE"
        const val ACTION_NEXT = "com.neo.dailybooks.TTS_NEXT"
        const val EXTRA_TITLE = "title"
        const val EXTRA_TEXT = "text"
        const val EXTRA_PLAYING = "playing"
        const val EXTRA_PROGRESS = "progress"
        const val EXTRA_TOTAL = "total"

        /** Dart 侧接收播放控制的通道名（`TtsService` 里注册 handler）。 */
        const val TTS_CONTROL_CHANNEL = "dailybooks/tts_control"

        private const val REQUEST_PREV = 11
        private const val REQUEST_PLAY_PAUSE = 12
        private const val REQUEST_NEXT = 13
        private const val REQUEST_STOP = 14

        /** 播放状态：1 = 播放中，0 = 已暂停，其它 / 缺省 = 未知（按播放中显示）。 */
        fun isPlaying(playing: String?): Boolean =
            playing != "0"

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

        fun start(
            context: Context,
            title: String,
            text: String,
            playing: String,
            progress: Long = 0L,
            total: Long = 0L,
        ) {
            ensureChannel(context)
            val intent = Intent(context, TtsForegroundService::class.java).apply {
                action = ACTION_START
                putExtra(EXTRA_TITLE, title)
                putExtra(EXTRA_TEXT, text)
                putExtra(EXTRA_PLAYING, playing)
                putExtra(EXTRA_PROGRESS, progress)
                putExtra(EXTRA_TOTAL, total)
            }
            if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.O) {
                context.startForegroundService(intent)
            } else {
                context.startService(intent)
            }
        }

        fun update(
            context: Context,
            title: String,
            text: String,
            playing: String,
            progress: Long = 0L,
            total: Long = 0L,
        ) {
            if (Build.VERSION.SDK_INT < Build.VERSION_CODES.O) return
            val intent = Intent(context, TtsForegroundService::class.java).apply {
                action = ACTION_UPDATE
                putExtra(EXTRA_TITLE, title)
                putExtra(EXTRA_TEXT, text)
                putExtra(EXTRA_PLAYING, playing)
                putExtra(EXTRA_PROGRESS, progress)
                putExtra(EXTRA_TOTAL, total)
            }
            context.startService(intent)
        }

        fun stop(context: Context) {
            context.stopService(Intent(context, TtsForegroundService::class.java))
        }
    }

    private var mediaSession: MediaSession? = null
    private var playing: Boolean = true
    private var title: String = "每日书单"
    private var text: String = "正在朗读"

    /** 当前段的序号 / 该段所在章（节 / 页）的段落总数：锁屏进度条用。 */
    private var progress: Long = 0L
    private var total: Long = 0L

    override fun onCreate() {
        super.onCreate()
        // 系统 MediaSession（framework，不需要 androidx.media）：
        // 同时提供 MediaButtonReceiver 硬件键支持与通知媒体样式。
        try {
            mediaSession = MediaSession(this, "每日书单朗读").apply {
                setCallback(object : MediaSession.Callback() {
                    override fun onPlay() = sendToDart("resume")
                    override fun onPause() = sendToDart("pause")
                    override fun onSkipToNext() = sendToDart("next")
                    override fun onSkipToPrevious() = sendToDart("prev")
                    override fun onStop() {
                        sendToDart("stop")
                        shutdown()
                    }
                })
                setFlags(
                    MediaSession.FLAG_HANDLES_MEDIA_BUTTONS or
                        MediaSession.FLAG_HANDLES_TRANSPORT_CONTROLS,
                )
                // 让蓝牙耳机 / 耳机线的按键也能驱动上面的回调。
                // 这个 action 字符串是系统约定值，framework 里没有公开常量，只能写字面量。
                setMediaButtonReceiver(
                    PendingIntent.getBroadcast(
                        this@TtsForegroundService,
                        0,
                        Intent("android.intent.action.MEDIA_BUTTON"),
                        PendingIntent.FLAG_UPDATE_CURRENT or PendingIntent.FLAG_MUTABLE,
                    ),
                )
            }
        } catch (e: Exception) {
            // 个别 ROM 不支持时退回普通通知，朗读本身不受影响。
            mediaSession = null
        }
    }

    override fun onBind(intent: Intent?): IBinder? = null

    override fun onStartCommand(intent: Intent?, flags: Int, startId: Int): Int {
        if (intent == null || intent.action == ACTION_STOP) {
            shutdown()
            return START_NOT_STICKY
        }
        val action = intent.action
        if (action == ACTION_PREV || action == ACTION_PLAY_PAUSE || action == ACTION_NEXT) {
            // 通知栏按钮：转成 Dart 调用，然后刷新通知状态。
            when (action) {
                ACTION_PREV -> sendToDart("prev")
                ACTION_PLAY_PAUSE -> sendToDart(if (playing) "pause" else "resume")
                ACTION_NEXT -> sendToDart("next")
            }
            // 暂停 / 播放由 Dart 处理完后通过 `update` 回传新的播放状态，
            // 这里先按本地猜测翻转一次，让按钮立刻有反馈。
            if (action == ACTION_PLAY_PAUSE) {
                playing = !playing
                updatePlaybackState()
                val manager = getSystemService(NotificationManager::class.java)
                manager.notify(NOTIFICATION_ID, buildNotification())
            }
            return START_NOT_STICKY
        }
        title = intent.getStringExtra(EXTRA_TITLE).orEmpty().ifEmpty { "每日书单" }
        text = intent.getStringExtra(EXTRA_TEXT).orEmpty().ifEmpty { "正在朗读" }
        playing = isPlaying(intent.getStringExtra(EXTRA_PLAYING))
        progress = (intent.getLongExtra(EXTRA_PROGRESS, 0L)).coerceAtLeast(0L)
        total = (intent.getLongExtra(EXTRA_TOTAL, 0L)).coerceAtLeast(0L)
        updatePlaybackState()
        startForeground(NOTIFICATION_ID, buildNotification())
        return START_NOT_STICKY
    }

    /** 把 MediaSession 的播放状态同步到系统（锁屏界面、蓝牙耳机都会跟着变）。 */
    private fun updatePlaybackState() {
        val state = if (playing) PlaybackState.STATE_PLAYING else PlaybackState.STATE_PAUSED
        val actions = PlaybackState.ACTION_PLAY or
            PlaybackState.ACTION_PAUSE or
            PlaybackState.ACTION_SKIP_TO_NEXT or
            PlaybackState.ACTION_SKIP_TO_PREVIOUS or
            PlaybackState.ACTION_STOP
        // 位置字段单位是毫秒；这里不知道音频真实时长，不能塞段落序号（锁屏进度条会显示乱值）。
        // 段落级进度继续由通知文案里的「第 N / M 段」表示。
        val builder = PlaybackState.Builder()
            .setActions(actions)
            .setState(state, PlaybackState.PLAYBACK_POSITION_UNKNOWN, if (playing) 1.0f else 0f)
        mediaSession?.setPlaybackState(builder.build())
    }

    /** 把按钮点击转成 Dart 侧的方法调用。 */
    private fun sendToDart(method: String) {
        FlutterEngineBridge.invokeTtsControl(method)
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

        // 四个动作都指向服务自身：服务收到后转成 Dart 调用。
        fun serviceIntent(requestCode: Int, action: String): PendingIntent =
            PendingIntent.getService(
                this,
                requestCode,
                Intent(this, TtsForegroundService::class.java).setAction(action),
                PendingIntent.FLAG_UPDATE_CURRENT or PendingIntent.FLAG_IMMUTABLE,
            )

        val prevAction = Notification.Action.Builder(
            R.drawable.ic_stat_book,
            "上一章",
            serviceIntent(REQUEST_PREV, ACTION_PREV),
        ).build()
        val playPauseAction = Notification.Action.Builder(
            R.drawable.ic_stat_book,
            if (playing) "暂停" else "播放",
            serviceIntent(REQUEST_PLAY_PAUSE, ACTION_PLAY_PAUSE),
        ).build()
        val nextAction = Notification.Action.Builder(
            R.drawable.ic_stat_book,
            "下一章",
            serviceIntent(REQUEST_NEXT, ACTION_NEXT),
        ).build()
        val stopAction = Notification.Action.Builder(
            R.drawable.ic_stat_book,
            "停止",
            serviceIntent(REQUEST_STOP, ACTION_STOP),
        ).build()

        val builder = if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.O) {
            Notification.Builder(this, CHANNEL_ID)
        } else {
            @Suppress("DEPRECATION")
            Notification.Builder(this)
        }
        // 有 MediaSession 时挂上系统媒体样式（锁屏媒体界面也会显示这四个按钮）。
        // 样式必须在 build() 之前设到 builder 上；Notification 对象本身没有 setStyle。
        val session = mediaSession
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.O && session != null) {
            try {
                builder.setStyle(
                    Notification.MediaStyle()
                        .setMediaSession(session.sessionToken)
                        .setShowActionsInCompactView(0, 1, 2, 3)
                )
            } catch (e: Exception) {
                // 样式挂不上不影响通知本体。
            }
        }
        return builder
            .setSmallIcon(R.drawable.ic_stat_book)
            .setContentTitle(title)
            .setContentText(text)
            .setContentIntent(contentIntent)
            .addAction(prevAction)
            .addAction(playPauseAction)
            .addAction(nextAction)
            .addAction(stopAction)
            .setOngoing(true)
            .setOnlyAlertOnce(true)
            .setCategory(Notification.CATEGORY_TRANSPORT)
            .build()
    }

    private fun shutdown() {
        try {
            mediaSession?.release()
        } catch (e: Exception) {
        }
        mediaSession = null
        // STOP_FOREGROUND_REMOVE 是 API 24+；低版本用带参数的重载同样可用。
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.N) {
            stopForeground(STOP_FOREGROUND_REMOVE)
        } else {
            stopForeground(true)
        }
        stopSelf()
    }
}