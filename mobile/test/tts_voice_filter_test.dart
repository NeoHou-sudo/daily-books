import 'package:daily_books/tts/tts_service.dart';
import 'package:flutter_test/flutter_test.dart';

void main() {
  group('中文音色过滤', () {
    test('只保留中文音色，英文音色被过滤掉', () {
      final List<TtsVoiceInfo> voices = filterChineseVoices(<dynamic>[
        <String, String>{'name': '普通话（女声）', 'locale': 'zh-CN'},
        <String, String>{'name': 'Samantha', 'locale': 'en-US'},
        <String, String>{'name': '粤语', 'locale': 'zh-HK'},
      ]);
      expect(voices.map((TtsVoiceInfo v) => v.locale).toList(),
          <String>['zh-CN', 'zh-HK']);
    });

    test('locale 是英文但名字里没中文时也丢掉', () {
      final List<TtsVoiceInfo> voices = filterChineseVoices(<dynamic>[
        <String, String>{'name': 'Alex', 'locale': 'en-GB'},
      ]);
      expect(voices, isEmpty);
    });

    test('locale 为空但名字里含中文也保留', () {
      final List<TtsVoiceInfo> voices = filterChineseVoices(<dynamic>[
        <String, String>{'name': '小雅（简体中文）', 'locale': ''},
        <String, String>{'name': 'Samantha', 'locale': 'en-GB'},
      ]);
      expect(voices.length, 1);
      expect(voices.single.name, '小雅（简体中文）');
    });

    test('ZH / zh-Hans / zh-Hant-419 等各种写法都算中文', () {
      final List<TtsVoiceInfo> voices = filterChineseVoices(<dynamic>[
        <String, String>{'name': 'a', 'locale': 'ZH-cn'},
        <String, String>{'name': 'b', 'locale': 'zh-Hans'},
        <String, String>{'name': 'c', 'locale': 'zh-Hant-TW'},
      ]);
      expect(voices.length, 3);
    });

    test('chineseOnly 为 false 时全收', () {
      final List<TtsVoiceInfo> voices = filterChineseVoices(
        <dynamic>[
          <String, String>{'name': '中文', 'locale': 'zh-CN'},
          <String, String>{'name': 'English', 'locale': 'en-US'},
        ],
        chineseOnly: false,
      );
      expect(voices.length, 2);
    });

    test('空列表与非 Map 项安全返回空', () {
      expect(filterChineseVoices(<dynamic>[]), isEmpty);
      expect(
        filterChineseVoices(<dynamic>['not a map', 42, null]),
        isEmpty,
      );
      expect(
        filterChineseVoices(<dynamic>[
          <String, String>{'name': '', 'locale': ''},
        ]),
        isEmpty,
      );
    });
  });

  group('音色去重', () {
    test('同名音色只留第一条', () {
      final List<TtsVoiceInfo> voices = filterChineseVoices(<dynamic>[
        <String, String>{'name': '小雅', 'locale': 'zh-CN'},
        <String, String>{'name': '小雅', 'locale': 'zh-CN'},
        <String, String>{'name': '小云', 'locale': 'zh-CN'},
      ]);
      expect(voices.map((TtsVoiceInfo v) => v.name).toList(),
          <String>['小雅', '小云']);
    });

    test('同名但 locale 不同的音色仍按 name 去重（安卓按名字选音色）', () {
      final List<TtsVoiceInfo> voices = filterChineseVoices(<dynamic>[
        <String, String>{'name': '小雅', 'locale': 'zh-CN'},
        <String, String>{'name': '小雅', 'locale': 'zh-TW'},
      ]);
      expect(voices.length, 1);
    });
  });

  group('音色展示文案', () {
    test('display 把名字与区域拼成一行', () {
      const TtsVoiceInfo voice = TtsVoiceInfo(name: '小雅', locale: 'zh-CN');
      expect(voice.display, '小雅（zh-CN）');
    });

    test('名字为空时只显示区域', () {
      const TtsVoiceInfo voice = TtsVoiceInfo(name: '', locale: 'zh-CN');
      expect(voice.display, 'zh-CN');
    });
  });
}