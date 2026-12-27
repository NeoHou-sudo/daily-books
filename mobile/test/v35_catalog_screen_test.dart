import 'package:daily_books/api/api_client.dart' show ApiException;
import 'package:daily_books/api/gateway.dart';
import 'package:daily_books/api/models.dart';
import 'package:daily_books/screens/catalog_screen.dart';
import 'package:flutter/material.dart';
import 'package:flutter_test/flutter_test.dart';

void main() {
  group('标签条与空态', () {
    testWidgets('标签条横向可滚动，含「全部」', (WidgetTester tester) async {
      await tester.pumpWidget(_app(tags: _manyTags()));
      await tester.pumpAndSettle();

      expect(find.text('全部'), findsOneWidget);
      expect(find.text('分类甲 10'), findsOneWidget);

      // 标签条本身是横向滚动的 ListView（窄屏下超出屏幕宽度的部分靠滑动看）。
      final Finder scroller = find.byType(ListView).first;
      final ListView scroll = tester.widget<ListView>(scroller);
      expect(scroll.scrollDirection, Axis.horizontal);
    });

    testWidgets('窄屏下标签条仍然横向滚动不溢出报错', (WidgetTester tester) async {
      tester.view.physicalSize = const Size(400, 800);
      tester.view.devicePixelRatio = 1.0;
      addTearDown(tester.view.reset);

      await tester.pumpWidget(_app(tags: _manyTags()));
      await tester.pumpAndSettle();

      final Finder scroller = find.byType(ListView).first;
      final ListView scroll = tester.widget<ListView>(scroller);
      expect(scroll.scrollDirection, Axis.horizontal);
      expect(find.text('分类甲 10'), findsOneWidget);
    });

    test('空态文案不含「后端导入」', () {
      final String hint = CatalogScreen.emptyHint(loggedIn: false);
      expect(hint, isNot(contains('后端导入')));
      expect(hint, contains('Z-Library'));
      expect(
        CatalogScreen.emptyHint(loggedIn: true),
        isNot(contains('后端导入')),
      );
    });
  });

  group('下拉刷新', () {
    testWidgets('下拉刷新会重新拉标签与书', (WidgetTester tester) async {
      final FakeClient client = FakeClient();
      await tester.pumpWidget(_app(client: client, tags: _manyTags()));
      await tester.pumpAndSettle();

      expect(client.tagsCalls, 1);
      expect(client.bookCalls, 1);

      await tester.drag(
        find.byType(ListView).last,
        const Offset(0, 160),
      );
      await tester.pumpAndSettle();

      expect(client.tagsCalls, greaterThan(1));
      expect(client.bookCalls, greaterThan(1));
    });
  });
}

Widget _app({FakeClient? client, List<TagCount> tags = const <TagCount>[]}) {
  return MaterialApp(
    home: CatalogScreen(
      client: client ?? FakeClient(tags: tags),
      onSessionLost: () {},
    ),
  );
}

List<TagCount> _manyTags() => <TagCount>[
  for (int i = 0; i < 12; i++) TagCount(tag: '分类${_cjk(i)}', count: 10 + i),
];

String _cjk(int i) => String.fromCharCode(0x7532 + i);

/// 假网关：记录调用次数，返回固定的标签与书。
class FakeClient implements BooksGateway {
  FakeClient({this.tags = const <TagCount>[]});

  final List<TagCount> tags;
  int tagsCalls = 0;
  int bookCalls = 0;
  int formatCalls = 0;

  @override
  String get baseUrl => '假网关';

  @override
  bool get isLocal => true;

  @override
  Future<AuthStatus> authStatus() async =>
      const AuthStatus(initialised: true, loggedIn: true);

  @override
  Future<void> login(String password) async {}

  @override
  Future<void> setup(String password) async {}

  @override
  Future<void> logout() async {}

  @override
  Future<List<Book>> todayBooks({int? count}) async => const <Book>[];

  @override
  Future<List<Book>> reshuffleBooks({int? count}) async => const <Book>[];

  @override
  Future<Quota> quota() async => const Quota(
        used: 0, limit: 0, remaining: 0, resetText: '', checkedAt: '',
      );

  @override
  Future<DownloadStart> startDownload(List<String> titles) async =>
      throw ApiException('不可用');

  @override
  Future<DownloadJob> downloadJob(String jobId) async =>
      throw ApiException('不可用');

  @override
  Future<List<TagCount>> catalogTags() async {
    tagsCalls++;
    return tags;
  }

  @override
  Future<CatalogPage> catalog({
    String tag = '',
    String query = '',
    int page = 1,
    int pageSize = 24,
    String format = '',
  }) async {
    bookCalls++;
    return const CatalogPage(
      total: 0, page: 1, pageSize: 24, pages: 1, books: <CatalogBook>[],
    );
  }

  @override
  Future<Map<String, dynamic>> settings() async => <String, dynamic>{};

  @override
  Future<void> updateSettings(Map<String, dynamic> values) async {}

  @override
  Future<Map<String, dynamic>> feedback(String title, String verdict) async =>
      <String, dynamic>{};

  /// 供 `LocalClient` 之外的假实现暴露格式接口（与 LocalClient 同名）。
  Future<List<Map<String, dynamic>>> catalogFormats() async {
    formatCalls++;
    return <Map<String, dynamic>>[<String, dynamic>{'ext': '', 'count': 0}];
  }
}