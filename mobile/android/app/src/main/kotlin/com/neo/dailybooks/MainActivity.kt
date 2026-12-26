package com.neo.dailybooks

import android.Manifest
import android.content.pm.PackageManager
import android.os.Build
import android.os.Bundle
import androidx.core.app.ActivityCompat
import androidx.core.content.ContextCompat
import io.flutter.embedding.android.FlutterActivity
import io.flutter.embedding.engine.FlutterEngine
import io.flutter.plugin.common.MethodChannel

/// 使用 audio_service 的 Activity，听书时由前台服务显示系统媒体通知。
class MainActivity : FlutterActivity() {
    override fun configureFlutterEngine(flutterEngine: FlutterEngine) {
        super.configureFlutterEngine(flutterEngine)
        // 服务拿不到引擎引用，这里存一份，供通知栏按钮回调 Dart。
        FlutterEngineBridge.attach(flutterEngine)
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
                    if (call.method == "start") {
                        TtsForegroundService.start(this, title, text, playing)
                    } else {
                        TtsForegroundService.update(this, title, text, playing)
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
    }

    override fun onDestroy() {
        super.onDestroy()
        FlutterEngineBridge.detach()
    }

    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        TtsForegroundService.ensureChannel(this)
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
