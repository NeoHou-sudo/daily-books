package com.neo.dailybooks

import android.Manifest
import android.content.Intent
import android.content.IntentFilter
import android.content.pm.PackageManager
import android.os.BatteryManager
import android.os.Build
import android.os.Bundle
import androidx.core.app.ActivityCompat
import androidx.core.content.ContextCompat
import io.flutter.embedding.android.FlutterActivity
import io.flutter.embedding.engine.FlutterEngine
import io.flutter.plugin.common.MethodChannel

/// 电量通道名：Dart 侧 `MethodChannel("dailybooks/battery")` 调 `level` 取电量百分比。
const val BATTERY_CHANNEL = "dailybooks/battery"

/// 使用 audio_service 的 Activity，听书时由前台服务显示系统媒体通知。
class MainActivity : FlutterActivity() {
    override fun configureFlutterEngine(flutterEngine: FlutterEngine) {
        super.configureFlutterEngine(flutterEngine)
        // 服务拿不到引擎引用，这里存一份，供通知栏按钮回调 Dart。
        FlutterEngineBridge.attach(flutterEngine)
        MethodChannel(
            flutterEngine.dartExecutor.binaryMessenger,
            BATTERY_CHANNEL,
        ).setMethodCallHandler { call, result ->
            when (call.method) {
                "level" -> {
                    result.success(batteryLevel())
                }
                else -> result.notImplemented()
            }
        }
        MethodChannel(
            flutterEngine.dartExecutor.binaryMessenger,
            "dailybooks/notifications",
        ).setMethodCallHandler { call, result ->
            when (call.method) {
                "start", "update" -> {
                    val title = call.argument<String>("title").orEmpty()
                    val text = call.argument<String>("text").orEmpty()
                    // Dart 侧把播放状态（1 = 播放中，0 = 已暂停）一并传过来，
                    // 服务据此把通知上的「暂停 / 播放」按钮显示成对的状态。
                    val playing = call.argument<String>("playing").orEmpty()
                    // 段落级进度（当前段序号 / 该段所在章的段落总数），锁屏进度条用。
                    val progress = (call.argument<Int>("progress") ?: 0).toLong()
                    val total = (call.argument<Int>("total") ?: 0).toLong()
                    if (call.method == "start") {
                        TtsForegroundService.start(this, title, text, playing, progress, total)
                    } else {
                        TtsForegroundService.update(this, title, text, playing, progress, total)
                    }
                    result.success(true)
                }
                "stop" -> {
                    TtsForegroundService.stop(this)
                    result.success(true)
                }
                else -> result.notImplemented()
            }
        }
        // 下载进度通知（后台下载前台服务）：Dart 侧 `DownloadNotification` 调
        // `show` / `update` / `hide`，通知栏显示「正在下载《书名》· 第 X / Y 本」。
        MethodChannel(
            flutterEngine.dartExecutor.binaryMessenger,
            "dailybooks/download",
        ).setMethodCallHandler { call, result ->
            val title = call.argument<String>("title").orEmpty()
            val text = call.argument<String>("text").orEmpty()
            when (call.method) {
                "show" -> {
                    DownloadForegroundService.show(this, title, text)
                    result.success(true)
                }
                "update" -> {
                    DownloadForegroundService.update(this, title, text)
                    result.success(true)
                }
                "hide" -> {
                    DownloadForegroundService.hide(this)
                    result.success(true)
                }
                else -> result.notImplemented()
            }
        }
        // 开源阅读（Legado）桥接：本地书打开走它的原生阅读器，进度能读回来。
        MethodChannel(
            flutterEngine.dartExecutor.binaryMessenger,
            LegadoBridge.LEGADO_CHANNEL,
        ).setMethodCallHandler(LegadoBridge.Handler(this))
        // 扫描版 PDF 的 OCR 桥接：逐页识别文字，产物是 TXT（AC5）。
        MethodChannel(
            flutterEngine.dartExecutor.binaryMessenger,
            OcrPlugin.OCR_CHANNEL,
        ).setMethodCallHandler(OcrPlugin.Handler(this))
    }

    override fun onDestroy() {
        super.onDestroy()
        FlutterEngineBridge.detach()
    }

    /**
     * 读一次系统电量，返回 0.0–1.0。
     *
     * 不加任何第三方依赖：Android 的电量一直挂在系统广播 `ACTION_BATTERY_CHANGED` 上，
     * `registerReceiver(null, ...)` 取静态值即可，不需要真的注册接收器。
     * 取不到时返回 null，Dart 侧按「不显示电量」处理。
     */
    private fun batteryLevel(): Double? {
        return try {
            val intent = registerReceiver(null, IntentFilter(Intent.ACTION_BATTERY_CHANGED))
                ?: return null
            val level = intent.getIntExtra(BatteryManager.EXTRA_LEVEL, -1)
            val scale = intent.getIntExtra(BatteryManager.EXTRA_SCALE, -1)
            if (level < 0 || scale <= 0) null else level.toDouble() / scale.toDouble()
        } catch (e: Exception) {
            null
        }
    }

    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        TtsForegroundService.ensureChannel(this)
        // 开源阅读首次访问 appDb 会同步建 Room 库（含 114 版迁移，几百毫秒）。
        // 不能落在 Flutter 首帧路径上，这里起一个线程预热。
        Thread {
            try {
                io.legado.app.data.appDb.bookDao.minOrder
            } catch (_: Exception) {
            }
        }.start()
        if (Build.VERSION.SDK_INT >= 33) {
            val permission = Manifest.permission.POST_NOTIFICATIONS
            if (ContextCompat.checkSelfPermission(this, permission) !=
                PackageManager.PERMISSION_GRANTED
            ) {
                ActivityCompat.requestPermissions(this, arrayOf(permission), 1001)
            }
        }
    }
}
