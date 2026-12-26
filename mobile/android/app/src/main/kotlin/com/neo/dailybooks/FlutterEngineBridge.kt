package com.neo.dailybooks

import io.flutter.embedding.engine.FlutterEngine
import io.flutter.plugin.common.MethodChannel

/// 前台服务与 Dart 之间的桥：服务本身拿不到 [FlutterEngine]，
/// 这里由 [MainActivity] 在引擎就绪时存一份引用，服务要用时通过
/// [invokeTtsControl] 发一次 `MethodChannel` 调用。
object FlutterEngineBridge {
    private var engine: FlutterEngine? = null

    /** 由 [MainActivity] 在 `configureFlutterEngine` 里调用。 */
    fun attach(flutterEngine: FlutterEngine) {
        engine = flutterEngine
    }

    /** 引擎被销毁时清空，避免持有已释放的引擎。 */
    fun detach() {
        engine = null
    }

    /**
     * 通知栏 / 蓝牙硬件键的播放控制转成 Dart 调用。
     *
     * [method] 取值：`pause` / `resume` / `next` / `prev` / `stop`。
     * 失败静默（服务在没有引擎时不该影响朗读）。
     */
    fun invokeTtsControl(method: String) {
        val current = engine ?: return
        try {
            MethodChannel(
                current.dartExecutor.binaryMessenger,
                TtsForegroundService.TTS_CONTROL_CHANNEL,
            ).invokeMethod(method, null)
        } catch (e: Exception) {
            // 引擎未就绪 / 通道未注册时忽略。
        }
    }
}