/// v3.14：统一配置文件 `dailybooks-config.json`。
///
/// 目标：用户在设置里改过的东西，重装 / 升级以后自动接着用，不用再改一遍。
///
/// - 位置：App 私有目录 `files/dailybooks-config.json`（与 `daily_books_state.json` 同目录）；
///   第一次启动（私有目录还没有这个文件）时会尝试读
///   `Android/data/com.neo.dailybooks/files/dailybooks-config.json`，读到就自动导入。
/// - 内容：所有非机密的应用 / 阅读 / 引擎设置 + 开源阅读样式快照 + 「哪些项是用户自己改过的」
///   （`meta.user_set`）。密码、密钥、登录态永远不写进配置文件。
/// - 写入：先写临时文件再改名（断电不会写出半截文件）；原文件损坏时改名为
///   `.corrupt-<时间>.bak` 备份，绝不悄悄删掉。
/// - 「用户自己改过」的判定：启动时和旧版本已有设置对比默认值（不一致 = 用户改过）；
///   之后每次保存都和上一次比，值变了就记成用户改过。
library;

import 'dart:async';
import 'dart:convert';
import 'dart:io';

import 'package:path_provider/path_provider.dart';
import 'package:shared_preferences/shared_preferences.dart';

import '../reader/reader_theme.dart';
import '../rust/native_bridge.dart';

/// 配置文件里允许出现的 SharedPreferences 键（白名单，绝不含密码 / 登录态）。
const List<String> kConfigPrefKeys = <String>[
  'app_theme_mode',
  'shelf_view',
  'feed_layout',
  'reader_font_family',
  'reader_font_size',
  'reader_line_height',
  'reader.legado_embed',
  'reader_replace_rules',
  ReaderPrefsKeys.kPageTurn,
  ReaderPrefsKeys.kFontId,
  ReaderPrefsKeys.kPaletteId,
  ReaderPrefsKeys.kFollowSystem,
  ReaderPrefsKeys.kFontSize,
  ReaderPrefsKeys.kLineHeight,
  ReaderPrefsKeys.kParagraphSpacing,
  ReaderPrefsKeys.kMarginTop,
  ReaderPrefsKeys.kMarginBottom,
  ReaderPrefsKeys.kMarginLeft,
  ReaderPrefsKeys.kMarginRight,
  ReaderPrefsKeys.kAlignment,
  ReaderPrefsKeys.kFirstLineIndent,
  ReaderPrefsKeys.kCustomBg,
  ReaderPrefsKeys.kCustomFg,
  ReaderPrefsKeys.kLightMode,
  ReaderPrefsKeys.kBrightness,
  ReaderPrefsKeys.kTapMode,
  ReaderPrefsKeys.kAutoSpeed,
  ReaderPrefsKeys.kOrientation,
  ReaderPrefsKeys.kImmersive,
  ReaderPrefsKeys.kVolumeKey,
  ReaderPrefsKeys.kPageAnimSpeed,
  ReaderPrefsKeys.kFontWeight,
  ReaderPrefsKeys.kHeader,
  ReaderPrefsKeys.kFooter,
  ReaderPrefsKeys.kClickActions,
];

/// 每个偏好键存进配置文件时用的类型（读回来按这个类型写回 SharedPreferences，
/// 避免 int / double 类型对不上导致阅读器读不到）。
const Map<String, String> _kPrefKinds = <String, String>{
  'app_theme_mode': 'string',
  'shelf_view': 'string',
  'feed_layout': 'string',
  'reader_font_family': 'string',
  'reader_font_size': 'double',
  'reader_line_height': 'double',
  'reader.legado_embed': 'bool',
  'reader_replace_rules': 'string',
  ReaderPrefsKeys.kPageTurn: 'string',
  ReaderPrefsKeys.kFontId: 'string',
  ReaderPrefsKeys.kPaletteId: 'string',
  ReaderPrefsKeys.kFollowSystem: 'bool',
  ReaderPrefsKeys.kFontSize: 'double',
  ReaderPrefsKeys.kLineHeight: 'double',
  ReaderPrefsKeys.kParagraphSpacing: 'double',
  ReaderPrefsKeys.kMarginTop: 'double',
  ReaderPrefsKeys.kMarginBottom: 'double',
  ReaderPrefsKeys.kMarginLeft: 'double',
  ReaderPrefsKeys.kMarginRight: 'double',
  ReaderPrefsKeys.kAlignment: 'string',
  ReaderPrefsKeys.kFirstLineIndent: 'int',
  ReaderPrefsKeys.kCustomBg: 'string',
  ReaderPrefsKeys.kCustomFg: 'string',
  ReaderPrefsKeys.kLightMode: 'string',
  ReaderPrefsKeys.kBrightness: 'double',
  ReaderPrefsKeys.kTapMode: 'string',
  ReaderPrefsKeys.kAutoSpeed: 'double',
  ReaderPrefsKeys.kOrientation: 'string',
  ReaderPrefsKeys.kImmersive: 'bool',
  ReaderPrefsKeys.kVolumeKey: 'bool',
  ReaderPrefsKeys.kPageAnimSpeed: 'double',
  ReaderPrefsKeys.kFontWeight: 'int',
  ReaderPrefsKeys.kHeader: 'string',
  ReaderPrefsKeys.kFooter: 'string',
  ReaderPrefsKeys.kClickActions: 'string',
};

/// Rust 引擎设置的默认值（与 `crates/dailybooks-core/src/config.rs` 一致），
/// 用来判断旧版本留下的值是不是用户改过的。
const Map<String, dynamic> kConfigEngineDefaults = <String, dynamic>{
  'book_count': 10,
  'zlib_base': '',
  'format_priority': <String>['epub', 'azw3', 'mobi', 'pdf', 'fb2', 'rtf', 'docx', 'txt'],
  'format_disabled': <String>[],
  'explore_ratio': 0.2,
  'auto_refill': true,
  'theme': 'warm',
  'llm_enabled': false,
  'llm_provider_id': '',
  'catalog_page_size': 24,
  'reader_theme': 'warm',
  'reader_font_size': 18.0,
  'reader_line_height': 1.8,
  'reader_font_family': '',
  'reader_page_mode': 'paged',
  'tts_enabled': false,
  'tts_voice': '',
  'tts_rate': 1.0,
  'tts_auto_next': true,
  'tts_backend': 'auto',
  'tts_engine': '',
  'tts_voice_locale': '',
  'webdav_url': '',
  'webdav_username': '',
  'webdav_dir': '/daily-books/',
  'webdav_auto_sync': false,
  'webdav_sync_mode': 'upload',
  'backup_enabled': true,
  'backup_keep_days': 7,
  'backup_include_db': true,
  'bookshelf_default_group': '默认',
  'source_auto_cache': true,
  'source_timeout_secs': 15,
  'zlib_allow_library': true,
  'zlib_allow_downloads': true,
  'zlib_record_search': false,
  'zlib_hide_cbz': false,
  'zlib_sync_done': false,
};

/// 设备相关、不跟着配置文件走的引擎键。
const Set<String> _kEngineSkipKeys = <String>{'download_dir'};

/// 机密键名特征：任何带这些字样的键都不进配置文件。
final RegExp _kSecretKeyPattern =
    RegExp(r'password|passwd|secret|token|cookie|session', caseSensitive: false);

/// 配置文件导入结果。
class ConfigImportResult {
  const ConfigImportResult({required this.ok, required this.message, this.applied = 0});

  final bool ok;
  final String message;
  final int applied;
}

/// 统一配置文件的读写器（全局单例 [instance]）。
class ConfigStore {
  ConfigStore._(this.prefs, this.bridge, this.dir);

  static ConfigStore? instance;

  static const int schemaVersion = 1;
  static const String fileName = 'dailybooks-config.json';

  final SharedPreferences prefs;
  final NativeBridge? bridge;
  final Directory? dir;

  final Map<String, dynamic> _settings = <String, dynamic>{};
  Map<String, Map<String, dynamic>> _userSet = <String, Map<String, dynamic>>{};
  Map<String, dynamic> _legado = <String, dynamic>{};
  Map<String, dynamic> _extra = <String, dynamic>{};
  String _updatedAt = '';
  String _migratedFrom = '';
  File? _file;

  Map<String, dynamic> get settings => Map<String, dynamic>.unmodifiable(_settings);
  Map<String, dynamic> get legado => Map<String, dynamic>.unmodifiable(_legado);
  String get migratedFrom => _migratedFrom;
  String get updatedAt => _updatedAt;
  File? get file => _file;

  /// 这个键是不是用户明确改过的（by: app / legado / file / import / migration）。
  bool isUserSet(String key) => _userSet.containsKey(key);

  /// 用户最后一次在哪一侧改的（app / legado / file / import / migration）。
  String? userSetBy(String key) => _userSet[key]?['by']?.toString();

  /// 读取某个键在配置文件里的当前值。
  dynamic valueOf(String key) => _settings[key];

  /// 启动时调用：读配置文件（没有就用当前设置生成一份），把里面的设置应用到本机。
  static Future<ConfigStore> init({
    required SharedPreferences prefs,
    NativeBridge? bridge,
    Directory? dir,
  }) async {
    Directory targetDir = dir ?? await getApplicationSupportDirectory();
    final ConfigStore store = ConfigStore._(prefs, bridge, targetDir);
    store._file = File('${targetDir.path}/$fileName');
    await store._bootstrap();
    instance = store;
    return store;
  }

  /// 仅测试用：构造一个不落盘的单例。
  static ConfigStore? get current => instance;

  static Timer? _debounce;

  /// 拖一下再写：连续改滑块时不会每个刻度都落盘一次。
  static void schedulePersist({String by = 'app'}) {
    if (instance == null) return;
    _debounce?.cancel();
    _debounce = Timer(const Duration(milliseconds: 600), () {
      unawaited(instance?.persist(by: by));
    });
  }

  Future<void> _bootstrap() async {
    final File primary = _file!;
    final File? external = await _externalFile();
    String? raw;
    bool fromExternal = false;
    if (await primary.exists()) {
      raw = await primary.readAsString();
      _migratedFrom = 'local-file';
    } else if (external != null && await external.exists()) {
      raw = await external.readAsString();
      fromExternal = true;
      _migratedFrom = 'external-file';
    }

    bool loaded = false;
    if (raw != null) {
      final Map<String, dynamic>? parsed = _tryParse(raw);
      if (parsed != null) {
        _absorbFile(parsed);
        loaded = true;
        await _applyToLive();
      } else {
        // 文件坏了：改名备份，绝不删；然后用本机现有设置继续。
        await _backupCorrupt(primary);
        if (fromExternal && external != null) await _backupCorrupt(external);
      }
    }

    final Map<String, dynamic> live = await _captureLive();
    if (loaded) {
      // 配置文件里有的以配置文件为准；本机多出来的（新版本新增的键）补进来，不算用户改过。
      for (final MapEntry<String, dynamic> e in live.entries) {
        _settings.putIfAbsent(e.key, () => e.value);
      }
      // 本机存在但配置文件里没有、且与默认值不同的旧设置，也算用户改过（升级场景）。
      final Map<String, Map<String, dynamic>> legacy = _heuristicUserSet(live);
      for (final MapEntry<String, Map<String, dynamic>> e in legacy.entries) {
        if (!_settings.containsKey(e.key)) continue;
        if (_settings[e.key] != live[e.key]) continue; // 配置文件已给了别的值，以配置文件为准
        _userSet.putIfAbsent(e.key, () => e.value);
      }
    } else {
      _settings
        ..clear()
        ..addAll(live);
      _userSet = _heuristicUserSet(live);
      _migratedFrom = fromExternal ? 'external-file' : 'legacy-live';
      await _migrateCanonicalPrefs();
    }
    await writeNow();
  }

  /// 把配置文件里的设置写进 SharedPreferences 与 Rust 引擎。
  Future<void> _applyToLive() async {
    final Map<String, dynamic> patch = <String, dynamic>{};
    for (final MapEntry<String, dynamic> e in _settings.entries) {
      final String key = e.key;
      if (key.startsWith('engine.')) {
        final String name = key.substring('engine.'.length);
        if (_engineKeyAllowed(name) && e.value != null) patch[name] = e.value;
      } else if (e.value != null) {
        await _writePref(key, e.value);
      }
    }
    if (patch.isNotEmpty) {
      await _updateEngine(patch);
    }
  }

  /// 旧版本只有 AppPrefs 的 `reader_font_size` 等键，没有阅读器的 `*_pref` 键；
  /// 首次升级时把它们迁到阅读器真正读的键上，避免「设置页改了、阅读器不认」。
  Future<void> _migrateCanonicalPrefs() async {
    try {
      if (!prefs.containsKey(ReaderPrefsKeys.kFontSize) &&
          prefs.containsKey('reader_font_size')) {
        final double v = (prefs.get('reader_font_size') as num).toDouble();
        if ((v - 17.0).abs() > 0.001) {
          await prefs.setDouble(ReaderPrefsKeys.kFontSize, v.clamp(12.0, 32.0).toDouble());
          _settings[ReaderPrefsKeys.kFontSize] = v.clamp(12.0, 32.0).toDouble();
          _userSet[ReaderPrefsKeys.kFontSize] = _stamp('migration');
        }
      }
      if (!prefs.containsKey(ReaderPrefsKeys.kLineHeight) &&
          prefs.containsKey('reader_line_height')) {
        final double v = (prefs.get('reader_line_height') as num).toDouble();
        if ((v - 1.8).abs() > 0.001) {
          await prefs.setDouble(ReaderPrefsKeys.kLineHeight, v.clamp(1.2, 3.0).toDouble());
          _settings[ReaderPrefsKeys.kLineHeight] = v.clamp(1.2, 3.0).toDouble();
          _userSet[ReaderPrefsKeys.kLineHeight] = _stamp('migration');
        }
      }
      if (!prefs.containsKey(ReaderPrefsKeys.kFontId) &&
          prefs.containsKey('reader_font_family')) {
        final String family = '${prefs.get('reader_font_family') ?? ''}'.trim();
        if (family.isNotEmpty) {
          final String id = family == 'Noto Serif CJK SC'
              ? 'serif'
              : (family == 'Noto Sans CJK SC' ? 'sans' : 'custom:$family');
          await prefs.setString(ReaderPrefsKeys.kFontId, id);
          _settings[ReaderPrefsKeys.kFontId] = id;
          _userSet[ReaderPrefsKeys.kFontId] = _stamp('migration');
        }
      }
    } catch (_) {}
  }

  /// 抓取本机当前所有白名单设置（偏好 + 引擎）。
  Future<Map<String, dynamic>> _captureLive() async {
    final Map<String, dynamic> out = <String, dynamic>{};
    for (final String key in kConfigPrefKeys) {
      final Object? v = prefs.get(key);
      if (v != null) out[key] = _normalizePref(key, v);
    }
    final Map<String, dynamic>? engine = await _fetchEngine();
    if (engine != null) {
      for (final MapEntry<String, dynamic> e in engine.entries) {
        if (!_engineKeyAllowed(e.key) || e.value == null) continue;
        out['engine.${e.key}'] = _normalizeEngine(e.key, e.value);
      }
    } else {
      // 引擎暂时拿不到：保留上一次已知的引擎值，不丢设置。
      for (final MapEntry<String, dynamic> e in _settings.entries) {
        if (e.key.startsWith('engine.')) out.putIfAbsent(e.key, () => e.value);
      }
    }
    return out;
  }

  Future<Map<String, dynamic>?> _fetchEngine() async {
    final NativeBridge? b = bridge;
    if (b == null || !b.available) return null;
    try {
      final Map<String, dynamic> res = await b.call('settings.get');
      if (res['ok'] == true && res['settings'] is Map) {
        return Map<String, dynamic>.from(res['settings'] as Map);
      }
    } catch (_) {}
    return null;
  }

  Future<void> _updateEngine(Map<String, dynamic> patch) async {
    final NativeBridge? b = bridge;
    if (b == null || !b.available) return;
    try {
      await b.call('settings.update', patch);
    } catch (_) {}
  }

  bool _engineKeyAllowed(String key) {
    if (_kEngineSkipKeys.contains(key)) return false;
    if (_kSecretKeyPattern.hasMatch(key)) return false;
    return kConfigEngineDefaults.containsKey(key);
  }

  dynamic _normalizeEngine(String key, dynamic value) {
    if (key == 'tts_rate' && value is num) {
      // 旧口径是「词/分钟」（180 = 正常语速），统一成 0.5–2.0 倍速。
      final double f = value.toDouble();
      final double mult = f > 2.0 ? f / 180.0 : f;
      return mult.clamp(0.5, 2.0).toDouble();
    }
    return value;
  }

  dynamic _normalizePref(String key, dynamic value) {
    final String kind = _kPrefKinds[key] ?? 'string';
    switch (kind) {
      case 'double':
        return value is num ? value.toDouble() : double.tryParse('$value') ?? 0.0;
      case 'int':
        return value is num ? value.toInt() : int.tryParse('$value') ?? 0;
      case 'bool':
        return value is bool ? value : '$value' == 'true';
      default:
        return '$value';
    }
  }

  Future<void> _writePref(String key, dynamic value) async {
    if (!_kPrefKinds.containsKey(key) || _kSecretKeyPattern.hasMatch(key)) return;
    final String kind = _kPrefKinds[key]!;
    try {
      switch (kind) {
        case 'double':
          await prefs.setDouble(key, (value as num).toDouble());
        case 'int':
          await prefs.setInt(key, (value as num).toInt());
        case 'bool':
          await prefs.setBool(key, value == true);
        default:
          await prefs.setString(key, '$value');
      }
    } catch (_) {}
  }

  /// 旧版本留下的设置里，哪些像是用户改过的（和默认值不同）。
  Map<String, Map<String, dynamic>> _heuristicUserSet(Map<String, dynamic> live) {
    final Map<String, Map<String, dynamic>> out = <String, Map<String, dynamic>>{};
    final Map<String, String> prefDefaults = _prefDefaults();
    for (final MapEntry<String, dynamic> e in live.entries) {
      if (e.key.startsWith('engine.')) {
        final String name = e.key.substring('engine.'.length);
        final dynamic def = kConfigEngineDefaults[name];
        if (!_sameJson(e.value, _normalizeEngine(name, def))) {
          out[e.key] = _stamp('migration');
        }
      } else {
        final String? def = prefDefaults[e.key];
        final String v = _encodePrefForCompare(e.value);
        if (def != null && v != def) out[e.key] = _stamp('migration');
      }
    }
    return out;
  }

  String _encodePrefForCompare(dynamic value) =>
      value is String ? value : jsonEncode(value);

  bool _isDefaultValue(String key, dynamic value) {
    if (key.startsWith('engine.')) {
      final String name = key.substring('engine.'.length);
      final dynamic def = kConfigEngineDefaults[name];
      if (!kConfigEngineDefaults.containsKey(name)) return false;
      return _sameJson(value, _normalizeEngine(name, def));
    }
    final String? def = _prefDefaults()[key];
    if (def == null) return false;
    return _encodePrefForCompare(value) == def;
  }

  Map<String, String> _prefDefaults() {
    final ReaderConfig d = ReaderConfig();
    return <String, String>{
      'app_theme_mode': 'system',
      'shelf_view': 'ibooks',
      'feed_layout': 'waterfall',
      'reader_font_family': '',
      'reader_font_size': '17.0',
      'reader_line_height': '1.8',
      'reader.legado_embed': 'true',
      'reader_replace_rules': '',
      ReaderPrefsKeys.kPageTurn: d.pageTurn.id,
      ReaderPrefsKeys.kFontId: 'serif',
      ReaderPrefsKeys.kPaletteId: d.paletteId,
      ReaderPrefsKeys.kFollowSystem: 'true',
      ReaderPrefsKeys.kFontSize: '18.0',
      ReaderPrefsKeys.kLineHeight: '1.8',
      ReaderPrefsKeys.kParagraphSpacing: '10.0',
      ReaderPrefsKeys.kMarginTop: '12.0',
      ReaderPrefsKeys.kMarginBottom: '12.0',
      ReaderPrefsKeys.kMarginLeft: '20.0',
      ReaderPrefsKeys.kMarginRight: '20.0',
      ReaderPrefsKeys.kAlignment: d.alignment.id,
      ReaderPrefsKeys.kFirstLineIndent: '0',
      ReaderPrefsKeys.kCustomBg: '',
      ReaderPrefsKeys.kCustomFg: '',
      ReaderPrefsKeys.kLightMode: d.lightMode.id,
      ReaderPrefsKeys.kBrightness: '0.5',
      ReaderPrefsKeys.kTapMode: d.tapMode.id,
      ReaderPrefsKeys.kAutoSpeed: '3.0',
      ReaderPrefsKeys.kOrientation: d.orientation.id,
      ReaderPrefsKeys.kImmersive: 'true',
      ReaderPrefsKeys.kVolumeKey: 'true',
      ReaderPrefsKeys.kPageAnimSpeed: '300.0',
      ReaderPrefsKeys.kFontWeight: '${d.fontWeight.id}',
      ReaderPrefsKeys.kHeader: d.header.encode(),
      ReaderPrefsKeys.kFooter: d.footer.encode(),
      ReaderPrefsKeys.kClickActions: d.clickActions.encode(),
    };
  }

  Map<String, dynamic> _stamp(String by) => <String, dynamic>{
        'by': by,
        'at': DateTime.now().toUtc().toIso8601String(),
      };

  Map<String, dynamic>? _tryParse(String raw) {
    try {
      final Object? decoded = jsonDecode(raw);
      if (decoded is! Map) return null;
      final Map<String, dynamic> map = Map<String, dynamic>.from(decoded);
      final Object? v = map['schema_version'];
      if (v is! num || v < 1) return null;
      if (map['settings'] is! Map) return null;
      return map;
    } catch (_) {
      return null;
    }
  }

  void _absorbFile(Map<String, dynamic> parsed) {
    _settings.clear();
    final Map<dynamic, dynamic> raw = parsed['settings'] as Map;
    for (final MapEntry<dynamic, dynamic> e in raw.entries) {
      final String key = '${e.key}';
      if (key.startsWith('engine.')) {
        if (_engineKeyAllowed(key.substring('engine.'.length)) && e.value != null) {
          _settings[key] = e.value;
        }
      } else if (_kPrefKinds.containsKey(key) && e.value != null) {
        if (!_kSecretKeyPattern.hasMatch(key)) {
          _settings[key] = _normalizePref(key, e.value);
        }
      }
    }
    _userSet = <String, Map<String, dynamic>>{};
    final Object? meta = parsed['meta'];
    if (meta is Map && meta['user_set'] is Map) {
      for (final MapEntry<dynamic, dynamic> e in (meta['user_set'] as Map).entries) {
        final String key = '${e.key}';
        if (e.value is Map) {
          _userSet[key] = <String, dynamic>{
            ...Map<String, dynamic>.from(e.value as Map),
            if (!(e.value as Map).containsKey('by')) 'by': 'file',
          };
        } else {
          _userSet[key] = _stamp('file');
        }
      }
    }
    _legado = parsed['legado'] is Map
        ? Map<String, dynamic>.from(parsed['legado'] as Map)
        : <String, dynamic>{};
    _updatedAt = '${parsed['updated_at'] ?? ''}';
    _extra = <String, dynamic>{
      for (final MapEntry<String, dynamic> e in parsed.entries)
        if (!const <String>{
          'schema_version',
          'app',
          'updated_at',
          'settings',
          'legado',
          'meta',
        }.contains(e.key))
          e.key: e.value,
    };
  }

  Future<void> _backupCorrupt(File f) async {
    try {
      final int ts = DateTime.now().millisecondsSinceEpoch;
      await f.rename('${f.path}.corrupt-$ts.bak');
    } catch (_) {}
  }

  /// 当前配置文件的完整 JSON 文本。
  Map<String, dynamic> _toJson() {
    return <String, dynamic>{
      ..._extra,
      'schema_version': schemaVersion,
      'app': 'daily-books',
      'updated_at': _updatedAt,
      'settings': Map<String, dynamic>.from(_settings),
      'legado': Map<String, dynamic>.from(_legado),
      'meta': <String, dynamic>{
        'user_set': _userSet,
        'migrated_from': _migratedFrom,
      },
    };
  }

  Future<File?> _externalFile() async {
    try {
      final Directory? ext = await getExternalStorageDirectory();
      if (ext == null) return null;
      return File('${ext.path}/$fileName');
    } catch (_) {
      return null;
    }
  }

  /// 把最新状态写回配置文件（临时文件 + 改名，断电不留半截文件）。
  Future<void> writeNow() async {
    final File? target = _file;
    if (target == null) return;
    _updatedAt = DateTime.now().toUtc().toIso8601String();
    final String text = const JsonEncoder.withIndent('  ').convert(_toJson());
    try {
      if (!await target.parent.exists()) await target.parent.create(recursive: true);
      final File tmp = File('${target.path}.tmp');
      await tmp.writeAsString(text, flush: true);
      try {
        await tmp.rename(target.path);
      } catch (_) {
        // 个别文件系统不支持覆盖式改名：退回直接写。
        await target.writeAsString(text, flush: true);
        try {
          await tmp.delete();
        } catch (_) {}
      }
    } catch (_) {}
  }

  /// 抓取本机当前设置，把和上次不一样的键记成「用户改过」，然后写文件。
  ///
  /// [by]：这次改动来自哪一侧（`app` / `legado`）。
  Future<void> persist({String by = 'app'}) async {
    final Map<String, dynamic> live = await _captureLive();
    final String at = DateTime.now().toUtc().toIso8601String();
    for (final MapEntry<String, dynamic> e in live.entries) {
      final bool existed = _settings.containsKey(e.key);
      if (existed && _sameJson(_settings[e.key], e.value)) continue;
      _settings[e.key] = e.value;
      // 新出现的键如果还是默认值，不算「用户改过」（例如阅读器第一次把一整批默认值写进偏好）。
      if (!existed && _isDefaultValue(e.key, e.value)) continue;
      _userSet[e.key] = <String, dynamic>{'by': by, 'at': at};
    }
    await writeNow();
  }

  /// 明确把某个键记成「用户改过」并保存（用于值没变但用户做了选择的场景）。
  Future<void> markUserSet(String key, {String by = 'app'}) async {
    _userSet[key] = _stamp(by);
    await persist(by: by);
  }

  /// 更新开源阅读的样式快照（不碰设置本身）。
  Future<void> setLegadoSnapshot(String name, Object? value, {String by = 'app'}) async {
    if (value == null) {
      _legado.remove(name);
    } else {
      _legado[name] = <String, dynamic>{
        'value': value,
        'by': by,
        'at': DateTime.now().toUtc().toIso8601String(),
      };
    }
    await writeNow();
  }

  /// 读一份之前存下的开源阅读样式快照的值，没有返回 null。
  dynamic legadoSnapshot(String name) {
    final Object? entry = _legado[name];
    if (entry is Map && entry.containsKey('value')) return entry['value'];
    return null;
  }

  bool _sameJson(dynamic a, dynamic b) {
    if (a == b) return true;
    if (a is num && b is num) return (a.toDouble() - b.toDouble()).abs() < 1e-9;
    try {
      return jsonEncode(a) == jsonEncode(b);
    } catch (_) {
      return false;
    }
  }

  /// 导出：把配置文件复制到 `Android/data/.../files/dailybooks-config.json`，
  /// 返回路径（非 Android 或拿不到外部目录时返回 null，私有目录那份始终在 [file]）。
  Future<String?> exportToExternal() async {
    await persist();
    final File? ext = await _externalFile();
    if (ext == null) return null;
    try {
      if (!await ext.parent.exists()) await ext.parent.create(recursive: true);
      await ext.writeAsString(
        const JsonEncoder.withIndent('  ').convert(_toJson()),
        flush: true,
      );
      return ext.path;
    } catch (_) {
      return null;
    }
  }

  /// 导入一份配置文件（字符串）：写进本机设置并合并「用户改过」记录。
  Future<ConfigImportResult> importJson(String raw) async {
    final Map<String, dynamic>? parsed = _tryParse(raw);
    if (parsed == null) {
      return const ConfigImportResult(
        ok: false,
        message: '导入失败：文件不是有效的每日书单配置文件。',
      );
    }
    final Map<String, dynamic> incoming = <String, dynamic>{};
    final Map<dynamic, dynamic> rawSettings = parsed['settings'] as Map;
    for (final MapEntry<dynamic, dynamic> e in rawSettings.entries) {
      final String key = '${e.key}';
      if (key.startsWith('engine.')) {
        final String name = key.substring('engine.'.length);
        if (_engineKeyAllowed(name) && e.value != null) {
          incoming[key] = _normalizeEngine(name, e.value);
        }
      } else if (_kPrefKinds.containsKey(key) &&
          e.value != null &&
          !_kSecretKeyPattern.hasMatch(key)) {
        incoming[key] = _normalizePref(key, e.value);
      }
    }
    if (incoming.isEmpty) {
      return const ConfigImportResult(
        ok: false,
        message: '导入失败：配置文件里没有可用的设置项。',
      );
    }
    final String at = DateTime.now().toUtc().toIso8601String();
    final Map<String, dynamic> enginePatch = <String, dynamic>{};
    for (final MapEntry<String, dynamic> e in incoming.entries) {
      if (e.key.startsWith('engine.')) {
        enginePatch[e.key.substring('engine.'.length)] = e.value;
      } else {
        await _writePref(e.key, e.value);
      }
      _settings[e.key] = e.value;
      _userSet[e.key] = <String, dynamic>{'by': 'file', 'at': at};
    }
    if (enginePatch.isNotEmpty) await _updateEngine(enginePatch);
    final Object? legado = parsed['legado'];
    if (legado is Map) {
      _legado = <String, dynamic>{..._legado, ...Map<String, dynamic>.from(legado)};
    }
    _migratedFrom = 'import';
    await writeNow();
    return ConfigImportResult(
      ok: true,
      message: '已导入配置文件：共 ${incoming.length} 项设置',
      applied: incoming.length,
    );
  }

  /// 导入一个配置文件。
  Future<ConfigImportResult> importFile(File f) async {
    try {
      return await importJson(await f.readAsString());
    } catch (error) {
      return ConfigImportResult(ok: false, message: '导入失败：读取文件出错（$error）');
    }
  }

  /// 供测试使用：不依赖 path_provider / 桥接，构造一个内存实例。
  static Future<ConfigStore> forTesting({
    required SharedPreferences prefs,
    Directory? dir,
    NativeBridge? bridge,
  }) async {
    final ConfigStore store = ConfigStore._(prefs, bridge, dir);
    if (dir != null) store._file = File('${dir.path}/$fileName');
    await store._bootstrap();
    instance = store;
    return store;
  }
}
