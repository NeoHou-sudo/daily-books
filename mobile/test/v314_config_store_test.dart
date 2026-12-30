import 'dart:convert';
import 'dart:io';

import 'package:daily_books/config/config_store.dart';
import 'package:daily_books/reader/reader_theme.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:path_provider_platform_interface/path_provider_platform_interface.dart';
import 'package:shared_preferences/shared_preferences.dart';

class _FakePathProvider extends PathProviderPlatform {
  _FakePathProvider(this.externalPath);

  final String externalPath;

  @override
  Future<String?> getExternalStoragePath() async => externalPath;
}

Future<Directory> _tmpDir(String name) async {
  final Directory d = await Directory.systemTemp.createTemp('v314_cfg_$name');
  addTearDown(() async {
    if (await d.exists()) await d.delete(recursive: true);
  });
  return d;
}

void main() {
  TestWidgetsFlutterBinding.ensureInitialized();

  setUp(() {
    ConfigStore.instance = null;
    PathProviderPlatform.instance = _FakePathProvider('/nonexistent_ext_dir');
  });

  group('v3.14 统一配置文件', () {
    test('首次启动：从旧设置生成配置文件，用户改过的项记进 user_set，默认值不记', () async {
      SharedPreferences.setMockInitialValues(<String, Object>{
        'app_theme_mode': 'dark',
        'shelf_view': 'list',
        'reader_font_size_pref': 18.0, // 默认值
        'reader_font_id': 'serif', // 默认值
        'reader_replace_rules': '{"enabled":true,"rules":[{"id":"r1","pattern":"广告","replacement":""}]}',
      });
      final SharedPreferences prefs = await SharedPreferences.getInstance();
      final Directory dir = await _tmpDir('first');
      final ConfigStore store =
          await ConfigStore.forTesting(prefs: prefs, dir: dir);

      final File f = File('${dir.path}/${ConfigStore.fileName}');
      expect(await f.exists(), isTrue);
      final Map<String, dynamic> json =
          Map<String, dynamic>.from(jsonDecode(await f.readAsString()) as Map);
      expect(json['schema_version'], 1);
      expect(json['settings']['app_theme_mode'], 'dark');
      expect(json['settings']['shelf_view'], 'list');

      expect(store.isUserSet('app_theme_mode'), isTrue);
      expect(store.userSetBy('app_theme_mode'), 'migration');
      expect(store.isUserSet('shelf_view'), isTrue);
      // 等于默认值的项不算用户改过（不会推给开源阅读）
      expect(store.isUserSet('reader_font_size_pref'), isFalse);
      expect(store.isUserSet('reader_font_id'), isFalse);
      // 替换规则也进配置文件（换机 / 重装不用重配）
      expect(json['settings']['reader_replace_rules'], contains('广告'));
      expect(store.isUserSet('reader_replace_rules'), isTrue);
    });

    test('旧版 AppPrefs 的字号/行距/字体会迁到阅读器真正读取的键', () async {
      SharedPreferences.setMockInitialValues(<String, Object>{
        'reader_font_size': 21.0,
        'reader_line_height': 2.1,
        'reader_font_family': 'Noto Sans CJK SC',
      });
      final SharedPreferences prefs = await SharedPreferences.getInstance();
      final Directory dir = await _tmpDir('migrate');
      final ConfigStore store =
          await ConfigStore.forTesting(prefs: prefs, dir: dir);

      expect(prefs.getDouble(ReaderPrefsKeys.kFontSize), 21.0);
      expect(prefs.getDouble(ReaderPrefsKeys.kLineHeight), 2.1);
      expect(prefs.getString(ReaderPrefsKeys.kFontId), 'sans');
      expect(store.isUserSet(ReaderPrefsKeys.kFontSize), isTrue);
      expect(store.isUserSet(ReaderPrefsKeys.kFontId), isTrue);
    });

    test('改设置后写回：值变了才标记用户改过；加一个默认值不标记', () async {
      SharedPreferences.setMockInitialValues(<String, Object>{
        'app_theme_mode': 'system',
      });
      final SharedPreferences prefs = await SharedPreferences.getInstance();
      final Directory dir = await _tmpDir('persist');
      final ConfigStore store =
          await ConfigStore.forTesting(prefs: prefs, dir: dir);
      expect(store.isUserSet('app_theme_mode'), isFalse);

      await prefs.setString('app_theme_mode', 'light');
      await store.persist();
      expect(store.isUserSet('app_theme_mode'), isTrue);
      expect(store.userSetBy('app_theme_mode'), 'app');
      expect(store.valueOf('app_theme_mode'), 'light');

      // 默认值新写入（例如阅读器第一次整体保存配置）：不标用户改过
      await prefs.setDouble(ReaderPrefsKeys.kParagraphSpacing, 10.0);
      await store.persist();
      expect(store.isUserSet(ReaderPrefsKeys.kParagraphSpacing), isFalse);
    });

    test('配置文件损坏：改名备份为 .corrupt-*.bak，不删文件、继续用本机设置', () async {
      final Directory dir = await _tmpDir('corrupt');
      final File f = File('${dir.path}/${ConfigStore.fileName}');
      await f.writeAsString('{ 这不是 JSON');
      SharedPreferences.setMockInitialValues(<String, Object>{
        'app_theme_mode': 'dark',
      });
      final SharedPreferences prefs = await SharedPreferences.getInstance();
      final ConfigStore store =
          await ConfigStore.forTesting(prefs: prefs, dir: dir);

      final List<FileSystemEntity> files = dir.listSync();
      final List<String> names =
          files.map((FileSystemEntity e) => e.path.split('/').last).toList();
      expect(names.any((String n) => n.contains('.corrupt-') && n.endsWith('.bak')), isTrue);
      expect(await f.exists(), isTrue, reason: '应重新写出有效配置文件');
      expect(store.valueOf('app_theme_mode'), 'dark');
    });

    test('新装第一次启动：私有目录没有配置时，自动读取 Android/data 目录里的配置文件', () async {
      final Directory base = await _tmpDir('external');
      final Directory ext = Directory('${base.path}/ext')..createSync(recursive: true);
      final Directory priv = Directory('${base.path}/priv')..createSync(recursive: true);
      final File extFile = File('${ext.path}/${ConfigStore.fileName}');
      await extFile.writeAsString(jsonEncode(<String, dynamic>{
        'schema_version': 1,
        'app': 'daily-books',
        'updated_at': '2026-12-30T00:00:00Z',
        'settings': <String, dynamic>{
          'app_theme_mode': 'dark',
          'reader_font_size_pref': 24.0,
          'engine.tts_rate': 1.5,
        },
        'meta': <String, dynamic>{
          'user_set': <String, dynamic>{
            'app_theme_mode': <String, dynamic>{'by': 'file'},
            'reader_font_size_pref': <String, dynamic>{'by': 'file'},
          },
        },
      }));
      PathProviderPlatform.instance = _FakePathProvider(ext.path);
      SharedPreferences.setMockInitialValues(<String, Object>{});
      final SharedPreferences prefs = await SharedPreferences.getInstance();
      final ConfigStore store =
          await ConfigStore.forTesting(prefs: prefs, dir: priv);

      expect(store.migratedFrom, 'external-file');
      expect(prefs.getString('app_theme_mode'), 'dark');
      expect(prefs.getDouble(ReaderPrefsKeys.kFontSize), 24.0);
      expect(store.isUserSet('app_theme_mode'), isTrue);
      expect(store.isUserSet(ReaderPrefsKeys.kFontSize), isTrue);
      // 外部文件被复制成私有配置
      expect(await File('${priv.path}/${ConfigStore.fileName}').exists(), isTrue);
    });

    test('导入配置：写进本机偏好并记成用户改过；敏感键一律忽略；旧语速折算成倍速', () async {
      SharedPreferences.setMockInitialValues(<String, Object>{});
      final SharedPreferences prefs = await SharedPreferences.getInstance();
      final Directory dir = await _tmpDir('import');
      final ConfigStore store =
          await ConfigStore.forTesting(prefs: prefs, dir: dir);

      final ConfigImportResult res = await store.importJson(jsonEncode(<String, dynamic>{
        'schema_version': 1,
        'settings': <String, dynamic>{
          'app_theme_mode': 'dark',
          'reader_palette_id': 'dark',
          'shelf_view': 'list',
          'engine.tts_rate': 180.0,
          'engine.book_count': 30,
          'password': 'leak',
          'session_secret': 'leak',
          'unknown_key': 'x',
        },
      }));
      expect(res.ok, isTrue);
      expect(prefs.getString('app_theme_mode'), 'dark');
      expect(prefs.getString(ReaderPrefsKeys.kPaletteId), 'dark');
      expect(store.valueOf('engine.tts_rate'), 1.0);
      expect(store.valueOf('engine.book_count'), 30);
      expect(store.isUserSet('app_theme_mode'), isTrue);
      expect(store.userSetBy('app_theme_mode'), 'file');
      expect(store.valueOf('password'), isNull);
      expect(store.valueOf('unknown_key'), isNull);

      final String exported = await File('${dir.path}/${ConfigStore.fileName}').readAsString();
      expect(exported.contains('password'), isFalse);
      expect(exported.contains('leak'), isFalse);
    });

    test('导入格式不对：返回中文错误，不改动现有设置', () async {
      SharedPreferences.setMockInitialValues(<String, Object>{'app_theme_mode': 'dark'});
      final SharedPreferences prefs = await SharedPreferences.getInstance();
      final Directory dir = await _tmpDir('badimport');
      final ConfigStore store =
          await ConfigStore.forTesting(prefs: prefs, dir: dir);
      final ConfigImportResult res = await store.importJson('不是 json');
      expect(res.ok, isFalse);
      expect(res.message, contains('导入失败'));
      expect(prefs.getString('app_theme_mode'), 'dark');
    });

    test('开源阅读样式快照可存可读', () async {
      SharedPreferences.setMockInitialValues(<String, Object>{});
      final SharedPreferences prefs = await SharedPreferences.getInstance();
      final Directory dir = await _tmpDir('snap');
      final ConfigStore store =
          await ConfigStore.forTesting(prefs: prefs, dir: dir);
      await store.setLegadoSnapshot('reader_style', <String, dynamic>{'textSize': 20});
      expect((store.legadoSnapshot('reader_style') as Map)['textSize'], 20);
    });
  });
}
