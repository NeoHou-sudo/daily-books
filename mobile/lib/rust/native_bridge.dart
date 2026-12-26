import 'dart:convert';
import 'dart:ffi';
import 'dart:io';

import 'package:ffi/ffi.dart';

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
    return _invoke(method, params);
  }

  DynamicLibrary _openLibrary() {
    final List<String> candidates = <String>[];

    if (Platform.isAndroid) {
      // Android 上由 jniLibs/<abi>/libdailybooks.so 提供，
      // 由 scripts/build_android_rust.sh 交叉编译并放入构建产物目录。
      candidates.addAll(<String>['libdailybooks.so', 'libdailybooks_ffi.so']);
    } else if (Platform.isIOS) {
      // iOS 上动态库随 App 一起打包并被 Flutter 预加载（静态链接 / -l 链接），
      // 用 process 取符号即可；这里先做准备，不依赖外部文件路径。
      try {
        return DynamicLibrary.process();
      } catch (_) {
        // 符号不存在时交给下方统一报错。
      }
      throw ArgumentError('iOS 上未找到 libdailybooks 符号（请用 cargo lipo 产物或静态链接打包）');
    } else {
      // 桌面端 host 自测/开发时的回退：允许显式指定路径，也尝试常见的构建产物位置。
      final String envPath = Platform.environment['DAILYBOOKS_FFI_PATH'] ?? '';
      if (envPath.trim().isNotEmpty) {
        candidates.add(envPath.trim());
      }
      if (Platform.isMacOS) {
        candidates.addAll(<String>[
          'libdailybooks.dylib',
          'libdailybooks_ffi.dylib',
          'libdailybooks.so',
          '../target/release/libdailybooks.dylib',
          '../target/release/libdailybooks_ffi.dylib',
          '../target/debug/libdailybooks.dylib',
          '../target/debug/libdailybooks_ffi.dylib',
          'target/release/libdailybooks.dylib',
          'target/release/libdailybooks_ffi.dylib',
          'target/debug/libdailybooks.dylib',
          'target/debug/libdailybooks_ffi.dylib',
        ]);
      } else if (Platform.isLinux) {
        candidates.addAll(<String>[
          'libdailybooks.so',
          'libdailybooks_ffi.so',
          '../target/release/libdailybooks.so',
          '../target/release/libdailybooks_ffi.so',
          '../target/debug/libdailybooks.so',
          '../target/debug/libdailybooks_ffi.so',
          'target/release/libdailybooks.so',
          'target/release/libdailybooks_ffi.so',
          'target/debug/libdailybooks.so',
          'target/debug/libdailybooks_ffi.so',
        ]);
      } else if (Platform.isWindows) {
        candidates.addAll(<String>[
          'dailybooks.dll',
          'dailybooks_ffi.dll',
          r'..\target\release\dailybooks.dll',
          r'..\target\release\dailybooks_ffi.dll',
          r'..\target\debug\dailybooks.dll',
          r'..\target\debug\dailybooks_ffi.dll',
          r'target\release\dailybooks.dll',
          r'target\release\dailybooks_ffi.dll',
          r'target\debug\dailybooks.dll',
          r'target\debug\dailybooks_ffi.dll',
        ]);
      }
    }

    for (final String name in candidates) {
      try {
        return DynamicLibrary.open(name);
      } catch (_) {
        // 继续尝试下一个候选路径。
      }
    }

    if (Platform.isMacOS) {
      try {
        return DynamicLibrary.process();
      } catch (_) {
        // 忽略：交给调用方统一报错。
      }
    }

    throw ArgumentError('无法加载 libdailybooks.so');
  }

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
