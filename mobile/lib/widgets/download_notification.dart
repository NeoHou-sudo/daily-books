import 'dart:io';

import 'package:flutter/foundation.dart' show visibleForTesting;
import 'package:flutter/services.dart';

/// 下载进度的系统通知栏（安卓前台服务 `DownloadForegroundService`）。
///
/// 通过 MethodChannel `dailybooks/download` 调原生侧 `show` / `update` / `hide`，
/// 通知栏显示「正在下载《书名》· 第 X / Y 本」。
/// 桌面端 / 测试环境没有这个通道时静默跳过，不影响下载本身。
class DownloadNotification {
  static const MethodChannel _channel = MethodChannel('dailybooks/download');

  /// 仅测试用：把平台判断固定成安卓（默认走真实平台判断）。
  @visibleForTesting
  static bool? debugAndroid;

  static bool get _isAndroid => debugAndroid ?? Platform.isAndroid;

  static Future<void> show(String title, String text) =>
      _invoke('show', title, text);

  static Future<void> update(String title, String text) =>
      _invoke('update', title, text);

  static Future<void> hide() => _invoke('hide', '', '');

  static Future<void> _invoke(String method, String title, String text) async {
    // 只有安卓有下载前台服务；桌面端 / 测试环境直接跳过。
    if (!_isAndroid) return;
    try {
      await _channel.invokeMethod<void>(
        method,
        <String, dynamic>{'title': title, 'text': text},
      );
    } catch (_) {
      // 没有通知通道：静默跳过。
    }
  }
}
