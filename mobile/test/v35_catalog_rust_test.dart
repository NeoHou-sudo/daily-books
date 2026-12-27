import 'package:daily_books/core/engine.dart';
import 'package:daily_books/core/store.dart';
import 'package:daily_books/local/local_client.dart';
import 'package:daily_books/rust/native_bridge.dart';
import 'package:flutter_test/flutter_test.dart';

/// 内存版状态存储：测试不落盘。
class _MemoryStore implements StateStore {
  Map<String, dynamic>? _state;

  @override
  Map<String, dynamic>? load() => _state;

  @override
  void save(Map<String, dynamic> state) {
    _state = state;
  }
}

LocalClient _client([NativeBridge? bridge]) =>
    LocalClient(LocalEngine(_MemoryStore()), bridge);

/// 假 Rust 引擎：记录每次调用的方法与参数，按方法名回固定数据。
class _FakeBridge extends NativeBridge {
  final Map<String, Map<String, dynamic>> results;

  final List<String> methods = <String>[];
  final List<Map<String, dynamic>> params = <Map<String, dynamic>>[];

  _FakeBridge(this.results) {
    available = true;
  }

  @override
  Future<Map<String, dynamic>> call(
    String method, [
    Map<String, dynamic> paramsIn = const <String, dynamic>{},
  ]) async {
    methods.add(method);
    params.add(paramsIn);
    return results[method] ??
        <String, dynamic>{'ok': false, 'error': '没有这个接口'};
  }
}

void main() {
  group('LocalClient 线上书库走 Rust 引擎', () {
    test('有 bridge 时 catalog() 调 catalog.search，参数映射 query→q', () async {
      final _FakeBridge bridge = _FakeBridge(<String, Map<String, dynamic>>{
        'catalog.search': <String, dynamic>{
          'ok': true,
          'total': 30,
          'page': 2,
          'page_size': 24,
          'pages': 2,
          'books': <Map<String, dynamic>>[
            <String, dynamic>{'title': '《三体》', 'author': '刘慈欣'},
          ],
        },
      });
      final LocalClient client = _client(bridge);

      final page = await client.catalog(
        tag: '男频网文',
        query: '三体',
        page: 2,
        pageSize: 24,
        format: 'epub',
      );

      expect(bridge.methods.single, 'catalog.search');
      final Map<String, dynamic> sent = bridge.params.single;
      expect(sent['q'], '三体');
      expect(sent['tag'], '男频网文');
      expect(sent['format'], 'epub');
      expect(sent['page'], 2);
      expect(sent['page_size'], 24);
      expect(page.total, 30);
      expect(page.pages, 2);
      expect(page.books.single.title, '《三体》');
    });

    test('有 bridge 时 catalogTags() 调 catalog.tags', () async {
      final _FakeBridge bridge = _FakeBridge(<String, Map<String, dynamic>>{
        'catalog.tags': <String, dynamic>{
          'ok': true,
          'tags': <Map<String, dynamic>>[
            <String, dynamic>{'tag': '男频网文', 'count': 7},
            <String, dynamic>{'tag': '全部', 'count': 30},
          ],
        },
      });
      final LocalClient client = _client(bridge);

      final tags = await client.catalogTags();

      expect(bridge.methods.single, 'catalog.tags');
      expect(tags.length, 2);
      expect(tags.first.tag, '男频网文');
      expect(tags.first.count, 7);
    });

    test('catalogFormats() 有 bridge 时调 catalog.formats', () async {
      final _FakeBridge bridge = _FakeBridge(<String, Map<String, dynamic>>{
        'catalog.formats': <String, dynamic>{
          'ok': true,
          'formats': <Map<String, dynamic>>[
            <String, dynamic>{'ext': 'epub', 'count': 30},
            <String, dynamic>{'ext': '', 'count': 30},
          ],
        },
      });
      final LocalClient client = _client(bridge);

      final formats = await client.catalogFormats();

      expect(bridge.methods.single, 'catalog.formats');
      expect(formats.first['ext'], 'epub');
    });

    test('没有 bridge 时回退本机引擎', () async {
      final LocalClient client = _client();

      expect(client.bridge, isNull);
      await client.catalog();
      await client.catalogTags();
      await client.catalogFormats();
      // 全程没有任何 Rust 调用：本机引擎直接返回空结果而不报错。
    });

    test('bridge 返回失败时回退本机引擎', () async {
      final _FakeBridge bridge = _FakeBridge(<String, Map<String, dynamic>>{
        'catalog.tags': <String, dynamic>{'ok': false, 'error': 'x'},
      });
      final LocalClient client = _client(bridge);

      final tags = await client.catalogTags();

      // bridge 说「失败」：LocalClient 回退本机引擎，本机书库为空时仍有「全部」。
      expect(bridge.methods, contains('catalog.tags'));
      expect(tags.length, 1);
      expect(tags.single.tag, '全部');
    });

    test('bridge 不可用时回退本机引擎', () async {
      final _FakeBridge bridge = _FakeBridge(<String, Map<String, dynamic>>{
        'catalog.tags': <String, dynamic>{'ok': true, 'tags': <Map>[]},
      })
        ..available = false;
      final LocalClient client = _client(bridge);

      await client.catalogTags();

      expect(bridge.methods, isEmpty);
    });
  });
}