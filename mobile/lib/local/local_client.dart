import 'dart:convert';

import '../api/api_client.dart' show ApiException;
import '../api/gateway.dart';
import '../api/models.dart';
import '../core/engine.dart';

/// 把纯 Dart 本地引擎包装成 [BooksGateway]，供界面直接调用。
///
/// 不发起任何网络请求；数据保存在本机 JSON 文件（由 LocalEngine 的 store 决定）。
class LocalClient implements BooksGateway {
  LocalClient(this.engine);

  final LocalEngine engine;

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
    final Map<String, dynamic> data = engine.catalog(
      tag: tag,
      q: query,
      page: page,
      pageSize: pageSize,
      format: format,
    );
    return CatalogPage.fromJson(data);
  }

  @override
  Future<Map<String, dynamic>> settings() async => engine.settings;

  @override
  Future<void> updateSettings(Map<String, dynamic> values) async {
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

  Map<String, dynamic> get engineInfo => <String, dynamic>{
        'catalog': engine.catalogTotal,
        'feedback': engine.feedback.length,
        'douban_pool': engine.doubanCount,
        'booklists': engine.booklistCount,
      };
}
