import 'dart:async';
import 'dart:convert';
import 'dart:io';

import 'package:http/http.dart' as http;

import 'gateway.dart';
import 'models.dart';
import 'session_store.dart';

/// 后端返回的业务错误（`{ok:false, error:"..."}` 或 FastAPI 的 `{detail:"..."}`）。
class ApiException implements Exception {
  const ApiException(this.message, {this.statusCode, this.unauthorized = false});

  final String message;
  final int? statusCode;
  final bool unauthorized;

  @override
  String toString() => message;
}

/// Daily Books 后端的 HTTP 封装。
///
/// - [baseUrl] 在构造时归一化（补 http://、去掉末尾 /）。
/// - 登录成功后把 `Set-Cookie` 里的 `db_session` 存进 [SessionStore]，
///   之后每个请求自动带上 `Cookie` 头。
/// - 统一解析错误：优先用后端的中文 `error`/`detail`，网络异常给出明确提示。
class ApiClient implements BooksGateway {
  ApiClient({
    required String baseUrl,
    required this.store,
    String? cookie,
  })  : baseUrl = normalizeBaseUrl(baseUrl),
        _cookie = cookie;

  @override
  final String baseUrl;
  final SessionStore store;

  @override
  bool get isLocal => false;

  String? _cookie;

  static const Duration _timeout = Duration(seconds: 20);

  bool get hasSession => (_cookie ?? '').isNotEmpty;

  static String normalizeBaseUrl(String raw) {
    String value = raw.trim();
    if (value.isEmpty) return value;
    if (!value.startsWith('http://') && !value.startsWith('https://')) {
      value = 'http://$value';
    }
    while (value.endsWith('/')) {
      value = value.substring(0, value.length - 1);
    }
    return value;
  }

  Uri _buildUri(String path, Map<String, String>? query) {
    final Uri uri = Uri.parse('$baseUrl$path');
    if (query == null || query.isEmpty) return uri;
    return uri.replace(
      queryParameters: <String, String>{
        ...uri.queryParameters,
        ...query,
      },
    );
  }

  Future<dynamic> _send(
    String method,
    String path, {
    Object? body,
    Map<String, String>? query,
    Duration? timeout,
  }) async {
    final Uri uri = _buildUri(path, query);
    final Map<String, String> headers = <String, String>{
      'Accept': 'application/json',
    };
    if (body != null) {
      headers['Content-Type'] = 'application/json; charset=utf-8';
    }
    final String? cookie = _cookie;
    if (cookie != null && cookie.isNotEmpty) {
      headers['Cookie'] = cookie;
    }
    final String? payload = body == null ? null : jsonEncode(body);
    final Duration wait = timeout ?? _timeout;

    late http.Response response;
    try {
      switch (method) {
        case 'GET':
          response = await http.get(uri, headers: headers).timeout(wait);
          break;
        case 'POST':
          response =
              await http.post(uri, headers: headers, body: payload).timeout(wait);
          break;
        case 'PUT':
          response =
              await http.put(uri, headers: headers, body: payload).timeout(wait);
          break;
        case 'DELETE':
          response = await http.delete(uri, headers: headers).timeout(wait);
          break;
        default:
          throw ArgumentError('不支持的请求方法：$method');
      }
    } on TimeoutException {
      throw const ApiException('连接后端超时。请确认后端已启动，手机和电脑在同一网络，且地址与端口正确。');
    } on SocketException {
      throw const ApiException('无法连接后端。请确认后端已在电脑/NAS 上运行，并且手机能访问这个地址。');
    } on http.ClientException catch (error) {
      throw ApiException('网络请求失败：${error.message}');
    }

    await _rememberCookie(response);
    return _decode(response);
  }

  /// 抓取响应里的 `Set-Cookie: db_session=...` 并持久化。
  Future<void> _rememberCookie(http.Response response) async {
    final String? setCookie = response.headers['set-cookie'];
    if (setCookie == null || setCookie.isEmpty) return;

    final RegExpMatch? match =
        RegExp(r'db_session=([^;]*)').firstMatch(setCookie);
    if (match == null) return;

    final String value = (match.group(1) ?? '').trim();
    if (value.isEmpty) {
      _cookie = null;
      await store.saveCookie(null);
      return;
    }
    _cookie = 'db_session=$value';
    await store.saveCookie(_cookie);
  }

  dynamic _decode(http.Response response) {
    final String text =
        utf8.decode(response.bodyBytes, allowMalformed: true).trim();
    dynamic decoded;
    if (text.isEmpty) {
      decoded = <String, dynamic>{};
    } else {
      try {
        decoded = jsonDecode(text);
      } catch (_) {
        throw ApiException(
          '后端返回的内容不是 JSON（HTTP ${response.statusCode}）。'
          '请确认地址填的是 Daily Books 后端地址（例如 http://192.168.1.10:8000）。',
          statusCode: response.statusCode,
        );
      }
    }

    final bool httpOk = response.statusCode >= 200 && response.statusCode < 300;
    final Map<String, dynamic>? map =
        decoded is Map<String, dynamic> ? decoded : null;

    if (response.statusCode == 401) {
      throw ApiException(
        _messageFrom(map, '登录已失效，请重新登录'),
        statusCode: 401,
        unauthorized: true,
      );
    }
    if (!httpOk || (map != null && map['ok'] == false)) {
      throw ApiException(
        _messageFrom(map, '请求失败（HTTP ${response.statusCode}）'),
        statusCode: response.statusCode,
      );
    }
    return decoded;
  }

  String _messageFrom(Map<String, dynamic>? map, String fallback) {
    if (map == null) return fallback;
    for (final String key in <String>['error', 'detail', 'message']) {
      final Object? value = map[key];
      if (value is String && value.trim().isNotEmpty) return value;
    }
    return fallback;
  }

  Future<Map<String, dynamic>> _getMap(
    String path, {
    Map<String, String>? query,
  }) async {
    final dynamic data = await _send('GET', path, query: query);
    if (data is Map<String, dynamic>) return data;
    throw const ApiException('后端返回的数据格式不正确。');
  }

  // ------------------------------------------------------------------ 认证

  Future<AuthStatus> authStatus() async {
    final Map<String, dynamic> data = await _getMap('/api/auth/status');
    return AuthStatus(
      initialised: data['initialised'] == true,
      loggedIn: data['logged_in'] == true,
    );
  }

  /// 登录成功后 Cookie 已经由 [_rememberCookie] 保存。
  Future<void> login(String password) async {
    await _send('POST', '/api/auth/login', body: <String, dynamic>{
      'password': password,
    });
  }

  /// 首次使用：设置管理密码（后端已初始化时返回 409）。
  Future<void> setup(String password) async {
    await _send('POST', '/api/auth/setup', body: <String, dynamic>{
      'password': password,
    });
  }

  Future<void> logout() async {
    try {
      await _send('POST', '/api/auth/logout');
    } finally {
      _cookie = null;
      await store.saveCookie(null);
    }
  }

  // ------------------------------------------------------------------ 书单

  Future<List<Book>> todayBooks({int? count}) async {
    final Map<String, dynamic> data = await _getMap(
      '/api/books/today',
      query: count == null ? null : <String, String>{'count': '$count'},
    );
    final Object? raw = data['books'];
    if (raw is! List) return const <Book>[];
    return raw
        .whereType<Map<String, dynamic>>()
        .map((Map<String, dynamic> item) => Book.fromJson(item))
        .toList(growable: false);
  }

  /// 换一批：从候选池换一组没看过的书（已点赞的会保留）。
  Future<List<Book>> reshuffleBooks({int? count}) async {
    final dynamic data = await _send(
      'POST',
      '/api/books/reshuffle',
      body: count == null ? <String, dynamic>{} : <String, dynamic>{'count': count},
    );
    final Map<String, dynamic> map =
        data is Map<String, dynamic> ? data : const <String, dynamic>{};
    final Object? raw = map['books'];
    if (raw is! List) return const <Book>[];
    return raw
        .whereType<Map<String, dynamic>>()
        .map((Map<String, dynamic> item) => Book.fromJson(item))
        .toList(growable: false);
  }

  // ------------------------------------------------------------------ 额度

  Future<Quota> quota() async {
    final Map<String, dynamic> data = await _getMap('/api/zlib/quota');
    return Quota.fromJson(data);
  }

  // ------------------------------------------------------------------ 下载

  Future<DownloadStart> startDownload(List<String> titles) async {
    final dynamic data = await _send(
      'POST',
      '/api/download',
      body: <String, dynamic>{'titles': titles},
    );
    final Map<String, dynamic> map =
        data is Map<String, dynamic> ? data : const <String, dynamic>{};
    return DownloadStart(
      jobId: map['job_id'] == null ? '' : '${map['job_id']}',
      total: _asInt(map['total']),
      remaining: _asInt(map['remaining']),
    );
  }

  Future<DownloadJob> downloadJob(String jobId) async {
    final Map<String, dynamic> data = await _getMap(
      '/api/download/${Uri.encodeComponent(jobId)}',
    );
    return DownloadJob.fromJson(data);
  }

  // ------------------------------------------------------------------ 线上书库

  Future<List<TagCount>> catalogTags() async {
    final dynamic data = await _send('GET', '/api/catalog/tags');
    final Object? raw = data is List
        ? data
        : (data is Map<String, dynamic> ? data['tags'] : null);
    if (raw is! List) return const <TagCount>[];
    return raw
        .whereType<Map<String, dynamic>>()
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
    final Map<String, String> params = <String, String>{
      'page': '$page',
      'page_size': '$pageSize',
    };
    final String cleanTag = tag.trim();
    if (cleanTag.isNotEmpty && cleanTag != '全部') {
      params['tag'] = cleanTag;
    }
    final String cleanQuery = query.trim();
    if (cleanQuery.isNotEmpty) {
      params['q'] = cleanQuery;
    }
    final String cleanFormat = format.trim();
    if (cleanFormat.isNotEmpty) {
      params['format'] = cleanFormat;
    }
    final Map<String, dynamic> data =
        await _getMap('/api/catalog', query: params);
    return CatalogPage.fromJson(data);
  }

  @override
  Future<Map<String, dynamic>> feedback(String title, String verdict) async {
    final dynamic data = await _send(
      'POST',
      '/api/feedback',
      body: <String, dynamic>{'title': title, 'verdict': verdict},
    );
    return data is Map<String, dynamic> ? data : const <String, dynamic>{};
  }

  // ------------------------------------------------------------------ 设置

  /// GET /api/settings 可能返回扁平的设置对象，也可能包在 `settings` 字段里。
  Future<Map<String, dynamic>> settings() async {
    final Map<String, dynamic> data = await _getMap('/api/settings');
    final Object? inner = data['settings'];
    if (inner is Map<String, dynamic>) return inner;
    return data;
  }

  Future<void> updateSettings(Map<String, dynamic> values) async {
    await _send('PUT', '/api/settings', body: values);
  }
}

int _asInt(Object? value) {
  if (value is int) return value;
  if (value is num) return value.toInt();
  if (value is String) return int.tryParse(value.trim()) ?? 0;
  return 0;
}
