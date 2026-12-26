/// v2 → v3 数据迁移：把旧版 `daily_books_state.json` 转成 `daily-books-bundle-v1`
/// 兼容数据结构，调用 Rust 的 `import.bundle` 一次性导入。
///
/// ## 调用点（已在 `main.dart` 接入）
///
/// `main()` 里 `bridge.init(dataHome: dir.path)` 之后、`runApp(...)` 之前调用：
///
/// ```dart
/// import 'data/bundle_migrator.dart';
/// ...
/// await Migrator.migrateIfNeeded(
///   bridge,
///   File('${dir.path}/daily_books_state.json'),
/// );
/// ```
///
/// 也可以在「设置 → 导入桌面数据」里对用户选中的旧文件调用同一方法。
///
/// ## 幂等性
///
/// - 旧文件不存在 → 直接跳过（不报错）；
/// - 迁移成功后会在旧文件旁边写 `daily_books_state.json.v3_migrated` 标记文件；
///   之后再次调用直接跳过，不会重复导入；
/// - 即使标记文件被删，Rust 侧 `import.bundle` 本身也是幂等导入。
///
/// ## 数据来源
///
/// 兼容 v2 安卓本地状态（`format: daily-books-local-state-v1`）与桌面导出的
/// `daily-books-bundle-v1`；两者的核心字段一致：
/// `settings / catalog / snapshot / douban_pool / feedback / tag_taste /
/// booklists / search_cache`。旧状态里的 `booklists` 是 `{day: {...}}` 映射、
/// `search_cache` 是 `{keyword: [cards]}` 映射，这里统一转成数组格式。
library;

import 'dart:convert';
import 'dart:io';

import '../rust/native_bridge.dart';

/// 迁移结果。
class MigrationResult {
  const MigrationResult({
    required this.ok,
    required this.migrated,
    required this.message,
    this.counts = const <String, dynamic>{},
  });

  /// 是否正常结束（没有异常/接口报错）。
  final bool ok;

  /// 是否真的执行了导入（`false` 表示没有旧数据或已迁移过）。
  final bool migrated;

  /// 中文说明，可直接展示或记录。
  final String message;

  /// `import.bundle` 返回的 `counts`（各表导入数量）。
  final Map<String, dynamic> counts;

  @override
  String toString() => 'MigrationResult(ok: $ok, migrated: $migrated, $message)';
}

/// v2 → v3 迁移器。
class Migrator {
  Migrator._();

  /// 迁移成功后的幂等标记文件（与旧状态文件同目录）。
  static File markerFileFor(File legacyStateFile) =>
      File('${legacyStateFile.path}.v3_migrated');

  /// 若旧数据尚未迁移，则导入 Rust 引擎；否则直接跳过。
  ///
  /// [legacyStateFile] 通常是 `main.dart` 里的
  /// `File('${dir.path}/daily_books_state.json')`。本方法不抛异常，失败时返回
  /// `ok: false` 的结果，调用方可以忽略返回值让 App 继续启动。
  static Future<MigrationResult> migrateIfNeeded(
    NativeBridge bridge,
    File legacyStateFile,
  ) async {
    try {
      bool exists = false;
      try {
        exists = await legacyStateFile.exists();
      } catch (_) {
        exists = false;
      }
      if (!exists) {
        return const MigrationResult(
          ok: true,
          migrated: false,
          message: '没有 v2 旧数据，无需迁移',
        );
      }

      final File marker = markerFileFor(legacyStateFile);
      bool migratedBefore = false;
      try {
        migratedBefore = await marker.exists();
      } catch (_) {
        migratedBefore = false;
      }
      if (migratedBefore) {
        return const MigrationResult(
          ok: true,
          migrated: false,
          message: 'v2 数据已迁移过，跳过',
        );
      }

      final String raw;
      try {
        raw = await legacyStateFile.readAsString();
      } catch (error) {
        return MigrationResult(
          ok: false,
          migrated: false,
          message: '读取旧数据失败：$error',
        );
      }
      if (raw.trim().isEmpty) {
        return const MigrationResult(
          ok: true,
          migrated: false,
          message: '旧数据文件为空，跳过迁移',
        );
      }

      final Object? decoded;
      try {
        decoded = jsonDecode(raw);
      } catch (error) {
        return MigrationResult(
          ok: false,
          migrated: false,
          message: '旧数据不是有效 JSON，跳过迁移：$error',
        );
      }
      if (decoded is! Map) {
        return const MigrationResult(
          ok: false,
          migrated: false,
          message: '旧数据格式不对（顶层不是 JSON 对象），跳过迁移',
        );
      }

      final Map<String, dynamic> legacy = _asMap(decoded);
      final Map<String, dynamic> bundle = buildBundle(legacy);

      final Map<String, dynamic> res = await bridge.call(
        'import.bundle',
        <String, dynamic>{'bundle': bundle},
      );
      if (res['ok'] != true) {
        return MigrationResult(
          ok: false,
          migrated: false,
          message: '导入 Rust 引擎失败：${res['error'] ?? '未知错误'}',
        );
      }

      final Map<String, dynamic> counts = _asMap(res['counts']);
      // 写标记文件；写失败也不影响本次导入结果（import.bundle 本身幂等）。
      try {
        await marker.writeAsString(
          jsonEncode(<String, dynamic>{
            'migrated_at': DateTime.now().millisecondsSinceEpoch / 1000,
            'source': legacyStateFile.path,
            'counts': counts,
          }),
          flush: true,
        );
      } catch (_) {}

      return MigrationResult(
        ok: true,
        migrated: true,
        message: '已迁移 v2 数据',
        counts: counts,
      );
    } catch (error) {
      return MigrationResult(
        ok: false,
        migrated: false,
        message: '迁移异常：$error',
      );
    }
  }

  /// 纯数据结构转换：把旧状态/旧 bundle 转成 `daily-books-bundle-v1`。
  ///
  /// 单独公开便于单元测试与诊断，不触碰文件与 FFI。
  static Map<String, dynamic> buildBundle(Map<String, dynamic> legacy) {
    final Map<String, dynamic> src = legacy['bundle'] is Map
        ? _asMap(legacy['bundle'])
        : legacy;

    final Map<String, dynamic> settings = _asMap(src['settings']);
    final Map<String, dynamic> snapshot = _asMap(src['snapshot']);
    final Map<String, dynamic> bundle = <String, dynamic>{
      'format': 'daily-books-bundle-v1',
      'version': _str(src['version'], fallback: '2.0.1'),
      'exported_at': _formatNow(),
      'settings': settings,
      'catalog': _asMapList(src['catalog']),
      'snapshot': <String, dynamic>{
        'zrecommend': _asList(snapshot['zrecommend']),
        'zlib_hot_queries': _asMap(snapshot['zlib_hot_queries']),
      },
      'douban_pool': _asList(src['douban_pool']),
      'feedback': _asMapList(src['feedback']),
      'tag_taste': _asMapList(src['tag_taste']),
      'booklists': _normaliseBooklists(src['booklists']),
      'search_cache': _normaliseSearchCache(src['search_cache']),
    };

    // 若输入本来就是 v3 bundle，则把书架/书源一并带上，避免丢字段。
    if (src['bookshelf'] is List) {
      bundle['bookshelf'] = _asMapList(src['bookshelf']);
    }
    if (src['sources'] is List) {
      bundle['sources'] = _asMapList(src['sources']);
    }
    return bundle;
  }

  // ---------------------------------------------------------------- 字段整理

  static List<Map<String, dynamic>> _normaliseBooklists(Object? raw) {
    if (raw is List) {
      return _asMapList(raw);
    }
    if (raw is Map) {
      final List<Map<String, dynamic>> rows = <Map<String, dynamic>>[];
      raw.forEach((Object? key, Object? value) {
        final Map<String, dynamic> item = _asMap(value);
        if (item.isEmpty) return;
        final Map<String, dynamic> copy = Map<String, dynamic>.of(item);
        if (_str(copy['day']).isEmpty) {
          copy['day'] = '$key';
        }
        rows.add(copy);
      });
      rows.sort((Map<String, dynamic> a, Map<String, dynamic> b) =>
          _str(a['day']).compareTo(_str(b['day'])));
      return rows;
    }
    return <Map<String, dynamic>>[];
  }

  static List<Map<String, dynamic>> _normaliseSearchCache(Object? raw) {
    if (raw is List) {
      return _asMapList(raw);
    }
    if (raw is Map) {
      final List<Map<String, dynamic>> rows = <Map<String, dynamic>>[];
      raw.forEach((Object? key, Object? value) {
        final String keyword = '$key';
        if (keyword.isEmpty || value is! List) return;
        rows.add(<String, dynamic>{
          'keyword': keyword,
          'cards': value,
          'created_at': 0,
        });
      });
      return rows;
    }
    return <Map<String, dynamic>>[];
  }

  static String _formatNow() {
    final DateTime now = DateTime.now();
    String two(int value) => value.toString().padLeft(2, '0');
    return '${now.year}-${two(now.month)}-${two(now.day)} '
        '${two(now.hour)}:${two(now.minute)}:${two(now.second)}';
  }

  static String _str(Object? value, {String fallback = ''}) {
    if (value == null) return fallback;
    final String text = value.toString().trim();
    return text.isEmpty ? fallback : text;
  }

  static Map<String, dynamic> _asMap(Object? raw) {
    if (raw is Map<String, dynamic>) return Map<String, dynamic>.of(raw);
    if (raw is Map) {
      return <String, dynamic>{
        for (final MapEntry<Object?, Object?> entry in raw.entries)
          '${entry.key}': entry.value,
      };
    }
    return <String, dynamic>{};
  }

  static List<dynamic> _asList(Object? raw) {
    if (raw is List) return List<dynamic>.of(raw);
    return <dynamic>[];
  }

  static List<Map<String, dynamic>> _asMapList(Object? raw) {
    if (raw is! List) return <Map<String, dynamic>>[];
    final List<Map<String, dynamic>> rows = <Map<String, dynamic>>[];
    for (final Object? item in raw) {
      if (item is Map) {
        rows.add(_asMap(item));
      }
    }
    return rows;
  }
}
