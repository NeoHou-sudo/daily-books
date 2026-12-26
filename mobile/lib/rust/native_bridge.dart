import 'dart:async';
import 'dart:convert';
import 'dart:ffi';
import 'dart:io';
import 'dart:isolate';

import 'package:ffi/ffi.dart';
import 'package:flutter/foundation.dart' show debugPrint, visibleForTesting;

typedef _FfiCallNative = Pointer<Utf8> Function(
  Pointer<Utf8> method,
  Pointer<Utf8> paramsJson,
);
typedef _FfiCallDart = Pointer<Utf8> Function(
  Pointer<Utf8> method,
  Pointer<Utf8> paramsJson,
);

typedef _FfiInitNative = Pointer<Utf8> Function(Pointer<Utf8> dataHome);
typedef _FfiInitDart = Pointer<Utf8> Function(Pointer<Utf8> dataHome);

typedef _FfiFreeNative = Void Function(Pointer<Utf8> ptr);
typedef _FfiFreeDart = void Function(Pointer<Utf8> ptr);

/// Rust 核心（`crates/dailybooks-ffi`）的 Dart 封装。
///
/// 每个方法都走统一的 C ABI：
/// `dailybooks_ffi_call(method, params_json)` 返回 malloc 分配的 JSON 字符串，
/// 读取后必须用 `dailybooks_ffi_free` 释放。
///
/// 引擎不可用（未打包 `.so`、加载失败、初始化失败）时 [available] 为 `false`，
/// [call] 不会抛异常，而是返回 `{ok: false, error: ...}`，页面据此降级提示。
class NativeBridge {
  NativeBridge();

  /// 最近一次初始化成功的实例，供没有拿到 bridge 的组件读取。
  static NativeBridge? instance;

  /// 静态判断：只有在 [init] 成功且引擎可用时为 true。
  static bool get isAvailable => instance?.available ?? false;

  /// 引擎是否可用。打开 `.so` 失败或 `app.info` 失败时为 false。
  bool available = false;

  /// 最近一次失败原因（中文，可直接展示）。
  String lastError = '';

  /// `app.info` 的返回内容。
  Map<String, dynamic> info = const <String, dynamic>{};

  _FfiCallDart? _callFn;
  _FfiFreeDart? _freeFn;
  _FfiInitDart? _initFn;
  String? _lastDataHome;

  /// 后台工作线程：所有 FFI 调用都在这里跑，界面线程只等结果。
  /// 为空表示退回「同步调用」（旧行为，仅作降级）。
  _BridgeWorker? _worker;

  /// 加载动态库并初始化服务；任何失败都只记录到 [lastError]，不抛异常。
  ///
  /// [dataHome] 为空时由 Rust 侧使用默认数据目录（Android 上建议传入
  /// App 私有目录，避免依赖 HOME 环境变量）。再次调用 [init] 未传 [dataHome]
  /// 时会沿用上一次传入的目录。
  Future<void> init({String? dataHome}) async {
    instance = this;
    if (dataHome != null) _lastDataHome = dataHome;
    available = false;
    lastError = '';
    info = const <String, dynamic>{};
    _callFn = null;
    _freeFn = null;
    _initFn = null;
    _worker?.dispose();
    _worker = null;

    // 先在后台线程里试一次；失败再退回同步调用（降级，界面可能短暂卡顿）。
    _BridgeWorker? worker;
    try {
      worker = await _BridgeWorker.start();
      final Map<String, dynamic> opened = await worker.request(<String, dynamic>{'type': 'open'});
      if (opened['ok'] != true) {
        throw StateError('${opened['error'] ?? '无法加载 libdailybooks.so'}');
      }
      final Map<String, dynamic> initRes = await worker.request(<String, dynamic>{
        'type': 'init',
        'dataHome': dataHome ?? _lastDataHome ?? '',
      });
      if (initRes['ok'] != true) {
        throw StateError('${initRes['error'] ?? 'Rust 引擎初始化失败'}');
      }
      final Map<String, dynamic> appInfo = await worker.call('app.info');
      if (appInfo['ok'] == true) {
        _worker = worker;
        available = true;
        info = appInfo;
        lastError = '';
        return;
      }
      worker.dispose();
      lastError = '${appInfo['error'] ?? 'Rust 引擎初始化失败'}';
      return;
    } catch (error) {
      // 后台线程不可用：先关掉半启动的工作线程，再退回原来的同步初始化。
      // 同步模式下长联网（例如探测 Z-Library 网址）会占住界面线程，所以这里要留日志。
      worker?.dispose();
      debugPrint('后台工作线程不可用，退回同步调用：$error');
      _initSync(dataHome);
      return;
    }
  }

  void _initSync(String? dataHome) {
    try {
      final DynamicLibrary library = _openLibrary();
      _callFn = library.lookupFunction<_FfiCallNative, _FfiCallDart>(
        'dailybooks_ffi_call',
      );
      _freeFn = library.lookupFunction<_FfiFreeNative, _FfiFreeDart>(
        'dailybooks_ffi_free',
      );
      try {
        _initFn = library.lookupFunction<_FfiInitNative, _FfiInitDart>(
          'dailybooks_ffi_init',
        );
      } catch (_) {
        // 旧版 .so 可能没有 init 符号；此时由首次 call 自动初始化。
        _initFn = null;
      }

      final _FfiInitDart? initFn = _initFn;
      if (initFn != null) {
        Pointer<Utf8>? homePtr;
        try {
          homePtr = (dataHome ?? _lastDataHome ?? '').toNativeUtf8();
          final Pointer<Utf8> out = initFn(homePtr);
          final Map<String, dynamic> result = _decodeAndFree(out);
          if (result['ok'] != true) {
            available = false;
            lastError = '${result['error'] ?? 'Rust 引擎初始化失败'}';
            return;
          }
        } finally {
          if (homePtr != null) {
            malloc.free(homePtr);
          }
        }
      }

      final Map<String, dynamic> appInfo =
          _invoke('app.info', const <String, dynamic>{});
      if (appInfo['ok'] == true) {
        available = true;
        info = appInfo;
        lastError = '';
      } else {
        available = false;
        lastError = '${appInfo['error'] ?? 'Rust 引擎初始化失败'}';
      }
    } catch (error) {
      available = false;
      lastError = '$error';
    }
  }

  /// 测试用：验证后台线程能启动并完成一次请求往返（不依赖动态库是否存在）。
  @visibleForTesting
  static Future<bool> debugWorkerRoundTrip() async {
    _BridgeWorker? worker;
    try {
      worker = await _BridgeWorker.start();
      final Map<String, dynamic> res = await worker.request(<String, dynamic>{'type': 'open'});
      // 有回包就说明消息通道通了（没有 .so 时内容是 {ok:false}，同样算通）。
      return res.containsKey('ok');
    } catch (_) {
      return false;
    } finally {
      worker?.dispose();
    }
  }

  /// 调用一个 Rust 方法并解析返回的 JSON 对象。
  ///
  /// 永远不抛异常：引擎不可用、空指针、非 JSON、解析失败都转成
  /// `{ok: false, error: '...'}`。
  Future<Map<String, dynamic>> call(
    String method, [
    Map<String, dynamic> params = const <String, dynamic>{},
  ]) async {
    if (!available) {
      return <String, dynamic>{
        'ok': false,
        'error': lastError.isNotEmpty ? lastError : 'Rust 引擎不可用',
      };
    }
    final _BridgeWorker? worker = _worker;
    if (worker != null) {
      return worker.call(method, params);
    }
    return _invoke(method, params);
  }

  DynamicLibrary _openLibrary() => _openLibraryFromIsolate();

  Map<String, dynamic> _invoke(String method, Map<String, dynamic> params) {
    final _FfiCallDart? callFn = _callFn;
    final _FfiFreeDart? freeFn = _freeFn;
    if (callFn == null || freeFn == null) {
      return <String, dynamic>{'ok': false, 'error': 'Rust 引擎不可用'};
    }

    Pointer<Utf8>? methodPtr;
    Pointer<Utf8>? paramsPtr;
    Pointer<Utf8>? resultPtr;
    try {
      final Pointer<Utf8> mPtr = method.toNativeUtf8();
      methodPtr = mPtr;
      final Pointer<Utf8> pPtr = jsonEncode(params).toNativeUtf8();
      paramsPtr = pPtr;
      final Pointer<Utf8> out = callFn(mPtr, pPtr);
      resultPtr = out;
      if (out == nullptr) {
        return <String, dynamic>{'ok': false, 'error': 'Rust 引擎返回空结果'};
      }
      final String raw = out.toDartString();
      final Object? decoded = jsonDecode(raw);
      if (decoded is Map) {
        return Map<String, dynamic>.from(decoded);
      }
      return <String, dynamic>{'ok': false, 'error': 'Rust 引擎返回格式错误'};
    } catch (error) {
      return <String, dynamic>{'ok': false, 'error': '调用 Rust 引擎失败：$error'};
    } finally {
      if (resultPtr != null && resultPtr != nullptr) {
        freeFn(resultPtr);
      }
      if (methodPtr != null) {
        malloc.free(methodPtr);
      }
      if (paramsPtr != null) {
        malloc.free(paramsPtr);
      }
    }
  }

  Map<String, dynamic> _decodeAndFree(Pointer<Utf8> ptr) {
    try {
      if (ptr == nullptr) {
        return <String, dynamic>{'ok': false, 'error': 'Rust 引擎返回空结果'};
      }
      final Object? decoded = jsonDecode(ptr.toDartString());
      if (decoded is Map) {
        return Map<String, dynamic>.from(decoded);
      }
      return <String, dynamic>{'ok': false, 'error': 'Rust 引擎返回格式错误'};
    } catch (error) {
      return <String, dynamic>{'ok': false, 'error': '解析 Rust 返回失败：$error'};
    } finally {
      if (ptr != nullptr) {
        _freeFn?.call(ptr);
      }
    }
  }

}

/// 后台工作线程：FFI 调用同步执行在它自己的 isolate 里，不会占住界面线程。
class _BridgeWorker {
  _BridgeWorker(this._isolate, this._send, this._receive);

  final Isolate _isolate;
  final SendPort _send;
  final ReceivePort _receive;
  final Map<int, Completer<Map<String, dynamic>>> _pending =
      <int, Completer<Map<String, dynamic>>>{};
  int _seq = 0;
  bool _disposed = false;

  static Future<_BridgeWorker> start() async {
    final ReceivePort receive = ReceivePort();
    final Isolate isolate = await Isolate.spawn(
      _bridgeWorkerMain,
      receive.sendPort,
      debugName: 'dailybooks-ffi',
      errorsAreFatal: false,
    );
    final Completer<SendPort> ready = Completer<SendPort>();
    _BridgeWorker? worker;
    // ReceivePort 只能监听一次：握手、异常通知、正常返回都在这一个监听里分发。
    receive.listen((dynamic message) {
      if (message is SendPort) {
        if (!ready.isCompleted) ready.complete(message);
        return;
      }
      final _BridgeWorker? current = worker;
      if (current == null) return;
      if (message is List && message.length >= 2) {
        // isolate 未捕获异常：把所有等待中的调用都失败掉。
        for (final Completer<Map<String, dynamic>> c in current._pending.values) {
          if (!c.isCompleted) {
            c.complete(<String, dynamic>{'ok': false, 'error': '后台线程异常：${message[0]}'});
          }
        }
        current._pending.clear();
        return;
      }
      current._onMessage(message);
    });
    final SendPort send = await ready.future.timeout(const Duration(seconds: 10));
    worker = _BridgeWorker(isolate, send, receive);
    return worker;
  }

  Future<Map<String, dynamic>> request(Map<String, dynamic> message) {
    if (_disposed) {
      return Future<Map<String, dynamic>>.value(
          <String, dynamic>{'ok': false, 'error': '后台线程已关闭'});
    }
    final int id = ++_seq;
    final Completer<Map<String, dynamic>> completer = Completer<Map<String, dynamic>>();
    _pending[id] = completer;
    _send.send(<String, dynamic>{...message, 'id': id});
    return completer.future.timeout(const Duration(minutes: 10), onTimeout: () {
      _pending.remove(id);
      return <String, dynamic>{'ok': false, 'error': '调用超时（10 分钟）'};
    });
  }

  Future<Map<String, dynamic>> call(
    String method, [
    Map<String, dynamic> params = const <String, dynamic>{},
  ]) {
    return request(<String, dynamic>{
      'type': 'call',
      'method': method,
      'params': jsonEncode(params),
    });
  }

  void _onMessage(dynamic message) {
    if (message is! Map) return;
    final int id = (message['id'] as num?)?.toInt() ?? 0;
    final Completer<Map<String, dynamic>>? completer = _pending.remove(id);
    if (completer == null || completer.isCompleted) return;
    final String raw = '${message['json'] ?? ''}';
    try {
      final Object? decoded = jsonDecode(raw);
      completer.complete(decoded is Map
          ? Map<String, dynamic>.from(decoded)
          : <String, dynamic>{'ok': false, 'error': 'Rust 引擎返回格式错误'});
    } catch (error) {
      completer.complete(<String, dynamic>{'ok': false, 'error': '解析 Rust 返回失败：$error'});
    }
  }

  void dispose() {
    if (_disposed) return;
    _disposed = true;
    for (final Completer<Map<String, dynamic>> c in _pending.values) {
      if (!c.isCompleted) {
        c.complete(<String, dynamic>{'ok': false, 'error': '后台线程已关闭'});
      }
    }
    _pending.clear();
    _receive.close();
    _isolate.kill(priority: Isolate.immediate);
  }
}

/// 工作线程入口（顶层函数，Isolate.spawn 要求）。
void _bridgeWorkerMain(SendPort out) {
  final ReceivePort inbox = ReceivePort();
  out.send(inbox.sendPort);
  _FfiCallDart? callFn;
  _FfiFreeDart? freeFn;
  _FfiInitDart? initFn;

  String takeString(Pointer<Utf8> ptr) {
    if (ptr == nullptr) return '{"ok":false,"error":"Rust 引擎返回空结果"}';
    try {
      return ptr.toDartString();
    } finally {
      freeFn?.call(ptr);
    }
  }

  inbox.listen((dynamic message) {
    if (message is! Map) return;
    final int id = (message['id'] as num?)?.toInt() ?? 0;
    final String type = '${message['type'] ?? ''}';
    try {
      if (type == 'open') {
        final DynamicLibrary library = _openLibraryFromIsolate();
        callFn = library.lookupFunction<_FfiCallNative, _FfiCallDart>('dailybooks_ffi_call');
        freeFn = library.lookupFunction<_FfiFreeNative, _FfiFreeDart>('dailybooks_ffi_free');
        try {
          initFn = library.lookupFunction<_FfiInitNative, _FfiInitDart>('dailybooks_ffi_init');
        } catch (_) {
          initFn = null;
        }
        out.send(<String, dynamic>{'id': id, 'json': '{"ok":true}'});
        return;
      }
      if (type == 'init') {
        if (initFn == null) {
          out.send(<String, dynamic>{'id': id, 'json': '{"ok":true}'});
          return;
        }
        final String home = '${message['dataHome'] ?? ''}';
        Pointer<Utf8>? homePtr;
        try {
          homePtr = home.toNativeUtf8();
          out.send(<String, dynamic>{'id': id, 'json': takeString(initFn!(homePtr))});
        } finally {
          if (homePtr != null) malloc.free(homePtr);
        }
        return;
      }
      if (type == 'call') {
        if (callFn == null) {
          out.send(<String, dynamic>{
            'id': id,
            'json': '{"ok":false,"error":"Rust 引擎未加载"}',
          });
          return;
        }
        final String method = '${message['method'] ?? ''}';
        final String params = '${message['params'] ?? '{}'}';
        Pointer<Utf8>? methodPtr;
        Pointer<Utf8>? paramsPtr;
        try {
          methodPtr = method.toNativeUtf8();
          paramsPtr = params.toNativeUtf8();
          out.send(<String, dynamic>{
            'id': id,
            'json': takeString(callFn!(methodPtr, paramsPtr)),
          });
        } finally {
          if (methodPtr != null) malloc.free(methodPtr);
          if (paramsPtr != null) malloc.free(paramsPtr);
        }
        return;
      }
    } catch (error) {
      out.send(<String, dynamic>{
        'id': id,
        'json': '{"ok":false,"error":"调用 Rust 引擎失败：${error.toString().replaceAll('"', "'")}"}',
      });
    }
  });
}

/// 在工作 isolate 里按同样的候选列表打开动态库。
DynamicLibrary _openLibraryFromIsolate() {
  if (Platform.isIOS) {
    try {
      return DynamicLibrary.process();
    } catch (_) {
      throw ArgumentError('iOS 上未找到 libdailybooks 符号（请用 cargo lipo 产物或静态链接打包）');
    }
  }
  for (final String name in _libraryCandidates()) {
    try {
      return DynamicLibrary.open(name);
    } catch (_) {
      // 继续尝试下一个。
    }
  }
  if (Platform.isMacOS) {
    try {
      return DynamicLibrary.process();
    } catch (_) {}
  }
  throw ArgumentError('无法加载 libdailybooks.so');
}

/// 动态库候选名（界面线程与工作线程共用）。
List<String> _libraryCandidates() {
  final List<String> candidates = <String>[];
  if (Platform.isAndroid) {
    candidates.addAll(<String>['libdailybooks.so', 'libdailybooks_ffi.so']);
  } else if (Platform.isIOS) {
    return <String>[];
  } else {
    final String envPath = Platform.environment['DAILYBOOKS_FFI_PATH'] ?? '';
    if (envPath.trim().isNotEmpty) candidates.add(envPath.trim());
    if (Platform.isMacOS) {
      candidates.addAll(<String>[
        'libdailybooks.dylib', 'libdailybooks_ffi.dylib', 'libdailybooks.so',
        '../target/release/libdailybooks.dylib', '../target/release/libdailybooks_ffi.dylib',
        '../target/debug/libdailybooks.dylib', '../target/debug/libdailybooks_ffi.dylib',
        'target/release/libdailybooks.dylib', 'target/release/libdailybooks_ffi.dylib',
        'target/debug/libdailybooks.dylib', 'target/debug/libdailybooks_ffi.dylib',
      ]);
    } else if (Platform.isLinux) {
      candidates.addAll(<String>[
        'libdailybooks.so', 'libdailybooks_ffi.so',
        '../target/release/libdailybooks.so', '../target/release/libdailybooks_ffi.so',
        '../target/debug/libdailybooks.so', '../target/debug/libdailybooks_ffi.so',
        'target/release/libdailybooks.so', 'target/release/libdailybooks_ffi.so',
        'target/debug/libdailybooks.so', 'target/debug/libdailybooks_ffi.so',
      ]);
    } else if (Platform.isWindows) {
      candidates.addAll(<String>[
        'dailybooks.dll', 'dailybooks_ffi.dll',
        r'..\target\release\dailybooks.dll', r'..\target\release\dailybooks_ffi.dll',
        r'..\target\debug\dailybooks.dll', r'..\target\debug\dailybooks_ffi.dll',
        r'target\release\dailybooks.dll', r'target\release\dailybooks_ffi.dll',
        r'target\debug\dailybooks.dll', r'target\debug\dailybooks_ffi.dll',
      ]);
    }
  }
  return candidates;
}
