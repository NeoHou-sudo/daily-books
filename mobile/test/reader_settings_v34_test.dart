import 'package:daily_books/reader/reader_theme.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:shared_preferences/shared_preferences.dart';

void main() {
  setUp(() {
    SharedPreferences.setMockInitialValues(<String, Object>{});
  });

  group('动画时长与字重的持久化', () {
    test('空存储返回默认值', () async {
      final SharedPreferences prefs = await SharedPreferences.getInstance();
      final ReaderConfig config = ReaderConfig.fromPrefs(prefs);
      expect(config.pageAnimSpeed, 300);
      expect(config.fontWeight, ReaderFontWeight.normal);
      expect(config.header.enabled, isTrue);
      expect(config.footer.visible, isTrue);
      expect(config.clickActions, ReaderClickActions.defaultClickActions);
    });

    test('写入后重新读取值一致', () async {
      final SharedPreferences prefs = await SharedPreferences.getInstance();
      final ReaderConfig edited = ReaderConfig()
        ..pageAnimSpeed = 520
        ..fontWeight = ReaderFontWeight.light
        ..header = const ReaderHeaderConfig(
          enabled: true,
          left: ReaderHeaderField.title,
          middle: ReaderHeaderField.chapter,
          right: ReaderHeaderField.progress,
        )
        ..footer = const ReaderHeaderConfig(enabled: false);
      await edited.persist(prefs);

      final ReaderConfig reloaded = ReaderConfig.fromPrefs(prefs);
      expect(reloaded.pageAnimSpeed, 520);
      expect(reloaded.fontWeight, ReaderFontWeight.light);
      expect(reloaded.header.left, ReaderHeaderField.title);
      expect(reloaded.header.middle, ReaderHeaderField.chapter);
      expect(reloaded.header.right, ReaderHeaderField.progress);
      expect(reloaded.footer.enabled, isFalse);
    });

    test('越界的动画时长被收敛到 150–600', () async {
      final SharedPreferences prefs = await SharedPreferences.getInstance();
      await prefs.setDouble(kPageAnimSpeed, 9000);
      expect(ReaderConfig.fromPrefs(prefs).pageAnimSpeed,
          ReaderConfig.maxPageAnimSpeed);
      await prefs.setDouble(kPageAnimSpeed, 1);
      expect(ReaderConfig.fromPrefs(prefs).pageAnimSpeed,
          ReaderConfig.minPageAnimSpeed);
    });

    test('字重写入非法值时回落到正常', () async {
      final SharedPreferences prefs = await SharedPreferences.getInstance();
      await prefs.setInt(kFontWeight, 7);
      expect(ReaderConfig.fromPrefs(prefs).fontWeight, ReaderFontWeight.normal);
    });

    test('默认构造与 fromPrefs 读取一致', () async {
      final SharedPreferences prefs = await SharedPreferences.getInstance();
      final ReaderConfig a = ReaderConfig();
      final ReaderConfig b = ReaderConfig.fromPrefs(prefs);
      expect(a.pageAnimSpeed, b.pageAnimSpeed);
      expect(a.fontWeight, b.fontWeight);
    });
  });

  group('页眉页脚配置', () {
    test('JSON 编解码往返一致', () {
      const ReaderHeaderConfig header = ReaderHeaderConfig(
        enabled: true,
        left: ReaderHeaderField.chapter,
        middle: ReaderHeaderField.none,
        right: ReaderHeaderField.battery,
      );
      final ReaderHeaderConfig? decoded = ReaderHeaderConfig.decode(header.encode());
      expect(decoded, isNotNull);
      expect(decoded!.enabled, isTrue);
      expect(decoded.left, ReaderHeaderField.chapter);
      expect(decoded.middle, ReaderHeaderField.none);
      expect(decoded.right, ReaderHeaderField.battery);
      expect(decoded.visible, isTrue);
    });

    test('整体关闭时 visible 为假；三栏全为无时也不显示', () {
      expect(
          const ReaderHeaderConfig(enabled: false).visible, isFalse);
      expect(
          const ReaderHeaderConfig(
            left: ReaderHeaderField.none,
            middle: ReaderHeaderField.none,
            right: ReaderHeaderField.none,
          ).visible,
          isFalse);
    });

    test('非法 JSON 返回 null（不抛异常）', () {
      expect(ReaderHeaderConfig.decode(null), isNull);
      expect(ReaderHeaderConfig.decode(''), isNull);
      expect(ReaderHeaderConfig.decode('不是JSON'), isNull);
      expect(ReaderHeaderConfig.decode('{"left":"nope"}')!.left,
          ReaderHeaderField.none);
    });

    test('栏内容取值：时间 / 电量 / 页码 / 进度 / 章节 / 书名', () {
      final DateTime now = DateTime(2026, 12, 27, 20, 41);
      expect(headerFieldText(ReaderHeaderField.time, now: now), '20:41');
      expect(headerFieldText(ReaderHeaderField.battery, battery: 0.86), '86%');
      expect(headerFieldText(ReaderHeaderField.battery, battery: null), '');
      expect(headerFieldText(ReaderHeaderField.page, page: 3, totalPages: 12), '3/12');
      expect(headerFieldText(ReaderHeaderField.page, page: 3, totalPages: 0), '3');
      expect(headerFieldText(ReaderHeaderField.progress, percent: 0.456), '46%');
      expect(headerFieldText(ReaderHeaderField.chapter, chapter: '第 3 章'), '第 3 章');
      expect(headerFieldText(ReaderHeaderField.title, title: '围城'), '围城');
      expect(headerFieldText(ReaderHeaderField.none), '');
    });

    test('ReaderConfig 上能问出页眉页脚有没有显示时间', () {
      // 默认页眉右栏、页脚左栏都是「时间」。
      final ReaderConfig defaults = ReaderConfig();
      expect(defaults.headerUsesTime, isTrue);
      expect(defaults.footerUsesTime, isTrue);
      // 页脚换成页码后就不再显示时间。
      final ReaderConfig withoutTime = ReaderConfig()
        ..footer = const ReaderHeaderConfig(right: ReaderHeaderField.page);
      expect(withoutTime.footerUsesTime, isFalse);
      // 页眉把三栏都换成非时间内容后也不显示时间。
      final ReaderConfig noTimeHeader = ReaderConfig()
        ..header = const ReaderHeaderConfig(
          left: ReaderHeaderField.chapter,
          middle: ReaderHeaderField.none,
          right: ReaderHeaderField.page,
        );
      expect(noTimeHeader.headerUsesTime, isFalse);
    });
  });

  group('九宫格点击区域', () {
    test('默认：左列上一页、右列下一页、中中菜单', () {
      final ReaderClickActions actions = ReaderClickActions.defaultClickActions;
      // 左列（0/3/6）上一页，右列（2/5/8）下一页，中中（4）菜单。
      expect(actions.cellAt(0), ReaderClickAction.prev);
      expect(actions.cellAt(3), ReaderClickAction.prev);
      expect(actions.cellAt(6), ReaderClickAction.prev);
      expect(actions.cellAt(2), ReaderClickAction.next);
      expect(actions.cellAt(5), ReaderClickAction.next);
      expect(actions.cellAt(8), ReaderClickAction.next);
      expect(actions.cellAt(4), ReaderClickAction.menu);
    });

    test('没有一格是菜单时强制恢复中中格', () {
      final ReaderClickActions none = ReaderClickActions(<ReaderClickAction>[
        ReaderClickAction.bookmark,
        ReaderClickAction.toc,
        ReaderClickAction.search,
        ReaderClickAction.prev,
        ReaderClickAction.prev,
        ReaderClickAction.next,
        ReaderClickAction.prev,
        ReaderClickAction.prev,
        ReaderClickAction.next,
      ]);
      final ReaderClickActions fixed =
          ReaderClickActions.ensureMenuCell(none);
      expect(fixed.cellAt(4), ReaderClickAction.menu);
      // 其余格子不动。
      expect(fixed.cellAt(0), ReaderClickAction.bookmark);
      expect(fixed.cellAt(8), ReaderClickAction.next);
    });

    test('已经有一格是菜单时保持原样', () {
      final ReaderClickActions withMenu = ReaderClickActions(<ReaderClickAction>[
        ReaderClickAction.prev,
        ReaderClickAction.prev,
        ReaderClickAction.next,
        ReaderClickAction.prev,
        ReaderClickAction.prev,
        ReaderClickAction.next,
        ReaderClickAction.prev,
        ReaderClickAction.menu,
        ReaderClickAction.next,
      ]);
      expect(ReaderClickActions.ensureMenuCell(withMenu).cellAt(7),
          ReaderClickAction.menu);
      expect(ReaderClickActions.ensureMenuCell(withMenu).cellAt(4),
          ReaderClickAction.prev);
    });

    test('九格动作持久化往返', () async {
      final SharedPreferences prefs = await SharedPreferences.getInstance();
      final ReaderConfig edited = ReaderConfig()
        ..clickActions = ReaderClickActions(<ReaderClickAction>[
          ReaderClickAction.toc,
          ReaderClickAction.search,
          ReaderClickAction.bookmark,
          ReaderClickAction.prev,
          ReaderClickAction.menu,
          ReaderClickAction.next,
          ReaderClickAction.chapterPrev,
          ReaderClickAction.chapterNext,
          ReaderClickAction.ttsToggle,
        ]);
      await edited.persist(prefs);
      final ReaderConfig reloaded = ReaderConfig.fromPrefs(prefs);
      expect(reloaded.clickActions.cellAt(0), ReaderClickAction.toc);
      expect(reloaded.clickActions.cellAt(4), ReaderClickAction.menu);
      expect(reloaded.clickActions.cellAt(8), ReaderClickAction.ttsToggle);
    });

    test('读不到菜单的旧数据会被纠正', () async {
      final SharedPreferences prefs = await SharedPreferences.getInstance();
      await prefs.setString(kClickActions, ReaderClickActions(<ReaderClickAction>[
        ReaderClickAction.next,
        ReaderClickAction.next,
        ReaderClickAction.next,
        ReaderClickAction.next,
        ReaderClickAction.next,
        ReaderClickAction.next,
        ReaderClickAction.next,
        ReaderClickAction.next,
        ReaderClickAction.next,
      ]).encode());
      expect(ReaderConfig.fromPrefs(prefs).clickActions.cellAt(4),
          ReaderClickAction.menu);
    });

    test('动作 id 解析与兜底', () {
      expect(ReaderClickAction.byId('bookmark'), ReaderClickAction.bookmark);
      expect(ReaderClickAction.byId('ttsToggle'), ReaderClickAction.ttsToggle);
      expect(ReaderClickAction.byId('unknown'), ReaderClickAction.none);
      expect(ReaderClickAction.values.length, 12);
    });
  });
}