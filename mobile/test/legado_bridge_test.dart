import 'dart:io';

import 'package:daily_books/reader/legado_channel.dart';
import 'package:daily_books/screens/bookshelf_screen.dart';
import 'package:flutter/services.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:shared_preferences/shared_preferences.dart';

const _fakeChannel = MethodChannel('dailybooks/legado');

void main() {
  TestWidgetsFlutterBinding.ensureInitialized();

  group('进度换算（与开源阅读 readProgress() 同口径）', () {
    test('index=4 / total=11 → 0.4（口径是 index/(total-1)）', () {
      // 任务清单里写的「index=4 / total=11 → 0.5」与它自己引用的公式不符：
      // 开源阅读 BookExtensions.kt:480 的 readProgress() 是
      //   durChapterIndex / (chapterCount - 1)
      // index=4、total=11 时是 4/10 = 0.4。这里按真源口径写测试，
      // 并把 index=5 → 0.5 一并覆盖，两条口径都固化。
      final double? pct = legadoProgressPercent(<String, Object>{
        'durChapterIndex': 4,
        'durChapterPos': 0,
        'totalChapterNum': 11,
      });
      expect(pct, closeTo(0.4, 1e-9));
    });

    test('index=5 / total=11 → 0.5', () {
      final double? pct = legadoProgressPercent(<String, Object>{
        'durChapterIndex': 5,
        'durChapterPos': 0,
        'totalChapterNum': 11,
      });
      expect(pct, closeTo(0.5, 1e-9));
    });

    test('index=0 且 pos=0 → 未读（null）', () {
      final double? pct = legadoProgressPercent(<String, Object>{
        'durChapterIndex': 0,
        'durChapterPos': 0,
        'totalChapterNum': 11,
      });
      expect(pct, isNull);
    });

    test('total<=1 → 1.0', () {
      final double? pct = legadoProgressPercent(<String, Object>{
        'durChapterIndex': 3,
        'durChapterPos': 100,
        'totalChapterNum': 1,
      });
      expect(pct, 1.0);
    });

    test('越界值夹在 0~1', () {
      final double? pct = legadoProgressPercent(<String, Object>{
        'durChapterIndex': 99,
        'durChapterPos': 0,
        'totalChapterNum': 11,
      });
      expect(pct, 1.0);
    });
  });

  group('路由决策（AC1 / AC7）', () {
    test('本地书（TXT）走开源阅读，不进自带阅读器', () {
      final LegadoRoute route = LegadoRoute(
        online: false,
        format: 'txt',
        filePath: '/data/user/0/com.neo.dailybooks/files/legado/测试书.txt',
        embedEnabled: true,
      );
      expect(route.useLegado, isTrue);
      expect(route.useBuiltInReader, isFalse);
    });

    for (final String format in <String>['epub', 'mobi', 'azw3', 'pdf', 'umd', 'zip']) {
      test('本地书（$format）走开源阅读', () {
        final LegadoRoute route = LegadoRoute(
          online: false,
          format: format,
          filePath: '/data/user/0/com.neo.dailybooks/files/legado/a.$format',
          embedEnabled: true,
        );
        expect(route.useLegado, isTrue);
      });
    }

    test('在线书仍走自带阅读器（AC7）', () {
      final LegadoRoute route = LegadoRoute(
        online: true,
        format: 'online',
        filePath: '',
        embedEnabled: true,
      );
      expect(route.useLegado, isFalse);
      expect(route.useBuiltInReader, isTrue);
    });

    test('开关关掉时本地书回退自带阅读器', () {
      final LegadoRoute route = LegadoRoute(
        online: false,
        format: 'txt',
        filePath: '/data/user/0/com.neo.dailybooks/files/legado/a.txt',
        embedEnabled: false,
      );
      expect(route.useLegado, isFalse);
      expect(route.useBuiltInReader, isTrue);
    });

    test('格式不支持时回退自带阅读器', () {
      final LegadoRoute route = LegadoRoute(
        online: false,
        format: 'online',
        filePath: '/sdcard/a.cbz',
        embedEnabled: true,
      );
      expect(route.useLegado, isFalse);
      expect(route.useBuiltInReader, isTrue);
    });
  });

  group('桥接通道（假通道）', () {
    test('openBook 把绝对路径带过去', () async {
      final File tmp = File('${Directory.systemTemp.path}/legado_bridge_probe.txt');
      await tmp.writeAsString('第一行正文。');
      try {
        String? openedPath;
        String? openedFileName;
        _fakeChannel.setMockMethodCallHandler((MethodCall call) async {
          if (call.method == 'openBook') {
            openedPath = call.arguments['path'] as String?;
            openedFileName = call.arguments['fileName'] as String?;
            return null;
          }
          return null;
        });

        final LegadoBridge bridge = LegadoBridge(_fakeChannel);
        final String? error = await bridge.openBook(
          path: tmp.path,
          fileName: tmp.path.split(Platform.pathSeparator).last,
          title: '测试书 TXT',
          author: '测试',
          progressPercent: 0.4,
        );
        expect(error, isNull);
        expect(openedPath, tmp.path);
        expect(openedFileName, endsWith('.txt'));

        // getProgress 读回的五个字段都能拿到
        _fakeChannel.setMockMethodCallHandler((MethodCall call) async {
          if (call.method == 'getProgress') {
            return <String, Object>{
              'durChapterIndex': 4,
              'durChapterPos': 0,
              'durChapterTitle': '第四章',
              'durChapterTime': 0,
              'totalChapterNum': 11,
            };
          }
          return null;
        });
        final Map<String, Object>? progress =
            await LegadoBridge(_fakeChannel).getProgress(tmp.path);
        expect(progress, isNotNull);
        expect(legadoProgressPercent(progress!), closeTo(0.4, 1e-9));

        _fakeChannel.setMockMethodCallHandler(null);
      } finally {
        await tmp.delete();
      }
    });

    test('openBook 把 replaceRules 原样带给 MethodChannel（v3.12 AC1）', () async {
      final File tmp = File('${Directory.systemTemp.path}/legado_bridge_rules.txt');
      await tmp.writeAsString('正文。');
      try {
        List<Object?>? receivedRules;
        bool sawKey = false;
        _fakeChannel.setMockMethodCallHandler((MethodCall call) async {
          if (call.method == 'openBook') {
            final Map<Object?, Object?> args = call.arguments as Map<Object?, Object?>;
            sawKey = args.containsKey('replaceRules');
            receivedRules = args['replaceRules'] as List<Object?>?;
            return null;
          }
          return null;
        });

        final List<Map<String, dynamic>> rules = <Map<String, dynamic>>[
          <String, dynamic>{
            'name': '去广告行',
            'pattern': r'本章未完.*',
            'replacement': '',
            'isRegex': true,
            'scopeTitle': false,
            'scopeContent': true,
            'enabled': true,
            'order': 0,
          },
        ];
        final String? error = await LegadoBridge(_fakeChannel).openBook(
          path: tmp.path,
          fileName: tmp.path.split(Platform.pathSeparator).last,
          replaceRules: rules,
        );
        expect(error, isNull);
        expect(sawKey, isTrue);
        expect(receivedRules, hasLength(1));
        final Map<Object?, Object?> rule = receivedRules!.first as Map<Object?, Object?>;
        expect(rule['name'], '去广告行');
        expect(rule['pattern'], r'本章未完.*');
        expect(rule['isRegex'], isTrue);
        expect(rule['scopeContent'], isTrue);
        expect(rule['order'], 0);

        // 规则为空时不传（Kotlin 侧按「只删旧规则」处理）。
        sawKey = false;
        receivedRules = null;
        final String? emptyError = await LegadoBridge(_fakeChannel).openBook(
          path: tmp.path,
          fileName: tmp.path.split(Platform.pathSeparator).last,
          replaceRules: const <Map<String, dynamic>>[],
        );
        expect(emptyError, isNull);
        expect(sawKey, isFalse);

        _fakeChannel.setMockMethodCallHandler(null);
      } finally {
        await tmp.delete();
      }
    });
  });

  group('reader.legado_embed 开关', () {
    test('默认开', () async {
      SharedPreferences.setMockInitialValues(<String, Object>{});
      expect(await legadoEmbedEnabled(), isTrue);
    });

    test('关掉后回退', () async {
      SharedPreferences.setMockInitialValues(<String, Object>{
        'reader.legado_embed': false,
      });
      expect(await legadoEmbedEnabled(), isFalse);
    });
  });
}