import 'dart:convert';

import '../api/api_client.dart' show ApiException;
import '../api/gateway.dart';
import '../api/models.dart';
import '../core/engine.dart';
import '../rust/native_bridge.dart';

/// 把纯 Dart 本地引擎包装成 [BooksGateway]，供界面直接调用。
///
/// 不发起任何网络请求；数据保存在本机 JSON 文件（由 LocalEngine 的 store 决定）。
///
/// 传 [bridge] 时，线上书库的标签与书单优先走 Rust 引擎（`catalog.tags` /
/// `catalog.search`，同步来的真实 Z-Library 书库）；引擎不可用或返回失败时
/// 回退到本机 Dart 引擎，保证书库始终能打开。
class LocalClient implements BooksGateway {
  LocalClient(this.engine, [this.bridge]);

  final LocalEngine engine;
  final NativeBridge? bridge;

  @override
  String get baseUrl => '本机离线引擎';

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
  Future<List<Book>> todayBooks({int? count}) async {
    final Map<String, dynamic> data = engine.todayBooklist(count);
    return _books(data['books']);
  }

  @override
  Future<List<Book>> reshuffleBooks({int? count}) async {
    final Map<String, dynamic> data = engine.reshuffle(count);
    return _books(data['books']);
  }

  List<Book> _books(Object? raw) {
    if (raw is! List) return const <Book>[];
    return raw
        .whereType<Map>()
        .map((Map item) => Book.fromJson(Map<String, dynamic>.from(item)))
        .toList(growable: false);
  }

  @override
  Future<Quota> quota() async => const Quota(
        used: 0,
        limit: 0,
        remaining: 0,
        resetText: '离线模式：下载请用浏览器打开 Z-Library 页面',
        checkedAt: '',
      );

  @override
  Future<DownloadStart> startDownload(List<String> titles) async {
    throw const ApiException('离线模式：点击单本书的「Z-Library」链接在浏览器中下载。');
  }

  @override
  Future<DownloadJob> downloadJob(String jobId) async {
    throw const ApiException('离线模式：下载由浏览器完成，没有后台任务。');
  }

  @override
  Future<List<TagCount>> catalogTags() async {
    final List<Map<String, dynamic>>? fromBridge = await _bridgeCatalogTags();
    if (fromBridge != null) {
      return fromBridge
          .map((Map<String, dynamic> item) => TagCount.fromJson(item))
          .toList(growable: false);
    }
    return engine
        .catalogTags()
        .map((Map<String, dynamic> item) => TagCount.fromJson(item))
        .toList(growable: false);
  }

  @override
  Future<CatalogPage> catalog({
    String tag = '',
    String query = '',
    int page = 1,
    int pageSize = 24,
    String format = '',
  }) async {
    final CatalogPage? fromBridge = await _bridgeCatalog(
      tag: tag,
      query: query,
      page: page,
      pageSize: pageSize,
      format: format,
    );
    if (fromBridge != null) return fromBridge;
    final Map<String, dynamic> data = engine.catalog(
      tag: tag,
      q: query,
      page: page,
      pageSize: pageSize,
      format: format,
    );
    return CatalogPage.fromJson(data);
  }

  // ---------------------------------------------------------------- Rust 书库

  /// Rust 引擎的标签（`catalog.tags`）；取不到时返回 null，由调用方回退本机引擎。
  ///
  /// 返回 null 代表「不能用 Rust 的数据」，不是「没有标签」。
  Future<List<Map<String, dynamic>>?> _bridgeCatalogTags() async {
    final NativeBridge? bridge = this.bridge;
    if (bridge == null || !bridge.available) return null;
    try {
      final Map<String, dynamic> res = await bridge.call('catalog.tags');
      if (res['ok'] != true) return null;
      return _mapList(res['tags']);
    } catch (_) {
      return null;
    }
  }

  /// Rust 引擎的书单（`catalog.search`）；取不到时返回 null，由调用方回退本机引擎。
  ///
  /// 参数映射：本机的 [query] → Rust 的 `q`，其余同名。
  Future<CatalogPage?> _bridgeCatalog({
    required String tag,
    required String query,
    required int page,
    required int pageSize,
    required String format,
  }) async {
    final NativeBridge? bridge = this.bridge;
    if (bridge == null || !bridge.available) return null;
    try {
      final Map<String, dynamic> res = await bridge.call(
        'catalog.search',
        <String, dynamic>{
          'tag': tag,
          'q': query,
          'format': format,
          'page': page,
          'page_size': pageSize,
        },
      );
      if (res['ok'] != true) return null;
      return CatalogPage.fromJson(res);
    } catch (_) {
      return null;
    }
  }

  List<Map<String, dynamic>> _mapList(Object? raw) {
    if (raw is! List) return const <Map<String, dynamic>>[];
    return raw
        .whereType<Map>()
        .map((Map item) => Map<String, dynamic>.from(item))
        .toList(growable: false);
  }

  @override
  Future<Map<String, dynamic>> settings() async {
    // v3.14：Rust 引擎在线时以它为准（以前这里永远读 Dart 旧引擎的
    // `daily_books_state.json`，数据页改的值 Rust 引擎根本看不到）。
    final NativeBridge? b = bridge;
    if (b != null && b.available) {
      try {
        final Map<String, dynamic> res = await b.call('settings.get');
        if (res['ok'] == true && res['settings'] is Map) {
          return Map<String, dynamic>.from(res['settings'] as Map);
        }
      } catch (_) {}
    }
    return engine.settings;
  }

  @override
  Future<void> updateSettings(Map<String, dynamic> values) async {
    final NativeBridge? b = bridge;
    if (b != null && b.available) {
      try {
        final Map<String, dynamic> res = await b.call('settings.update', values);
        if (res['ok'] == true) return;
        throw ApiException('保存设置失败：${res['error'] ?? '未知错误'}');
      } catch (e) {
        if (e is ApiException) rethrow;
        throw ApiException('保存设置失败：$e');
      }
    }
    engine.updateSettings(values);
  }

  @override
  Future<Map<String, dynamic>> feedback(String title, String verdict) async {
    return engine.setFeedback(title, verdict);
  }

  // ---------------------------------------------------------------- 本地扩展

  Future<Map<String, dynamic>> importBundleText(String text) async {
    final Object? decoded = jsonDecode(text);
    if (decoded is! Map) {
      throw const ApiException('导入失败：文件内容不是有效的 JSON 对象。');
    }
    return engine.importBundle(Map<String, dynamic>.from(decoded));
  }

  Future<Map<String, dynamic>> importBundleMap(Map<String, dynamic> bundle) async {
    return engine.importBundle(bundle);
  }

  Future<String> exportStateText() async => jsonEncode(engine.exportState());

  Future<void> resetTaste() async => engine.resetTaste();

  Map<String, dynamic> get biasInfo => engine.biasInfo;

  List<Map<String, dynamic>> get localFormats => engine.catalogFormats();

  /// 线上书库格式筛选（`catalog.formats`）：取不到时回退本机引擎。
  ///
  /// 元素形状 `{ext, count}`，与本机 `catalogFormats()` 一致，界面不用区分来源。
  Future<List<Map<String, dynamic>>> catalogFormats() async {
    final NativeBridge? bridge = this.bridge;
    if (bridge != null && bridge.available) {
      try {
        final Map<String, dynamic> res = await bridge.call('catalog.formats');
        if (res['ok'] == true) {
          final List<Map<String, dynamic>> items = _mapList(res['formats']);
          if (items.isNotEmpty) return items;
        }
      } catch (_) {
        // 忽略：拿不到格式筛选不影响书单。
      }
    }
    return engine.catalogFormats();
  }

  Map<String, dynamic> get engineInfo => <String, dynamic>{
        'catalog': engine.catalogTotal,
        'feedback': engine.feedback.length,
        'douban_pool': engine.doubanCount,
        'booklists': engine.booklistCount,
      };
}
