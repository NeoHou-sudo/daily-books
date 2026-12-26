/// 书签：按书存 `SharedPreferences`，记录章节、页码与正文摘要，点击可跳回。
library;

import 'dart:convert';

import 'package:flutter/foundation.dart';
import 'package:shared_preferences/shared_preferences.dart';

/// 一条书签。
class Bookmark {
  Bookmark({
    required this.id,
    required this.title,
    required this.pageIndex,
    required this.totalPages,
    required this.offset,
    required this.chapterIndex,
    required this.chapterTitle,
    required this.summary,
    required this.percent,
    required this.time,
  });

  /// 唯一 id（书名 + 页码 + 偏移拼接，便于去重）。
  final String id;

  /// 书名。
  final String title;

  /// 页码（从 0 开始；无分页时可用章节序号 / 滚动位置代替）。
  final int pageIndex;

  /// 总页数（0 表示未知）。
  final int totalPages;

  /// 正文字符偏移（TXT / 在线章节的绝对定位）。
  final int offset;

  /// 章节序号（在线书有效）。
  final int chapterIndex;

  /// 章节标题。
  final String chapterTitle;

  /// 正文摘要（选中文字或正文开头截断）。
  final String summary;

  /// 0.0–1.0 的整体阅读进度。
  final double percent;

  /// 添加时间（可读字符串，如 `12/26 09:31`）。
  final String time;

  Map<String, dynamic> toJson() => <String, dynamic>{
        'id': id,
        'title': title,
        'page': pageIndex,
        'total': totalPages,
        'offset': offset,
        'chapter': chapterIndex,
        'chapter_title': chapterTitle,
        'summary': summary,
        'percent': percent,
        'time': time,
      };

  static Bookmark fromJson(Map<String, dynamic> json) => Bookmark(
        id: _string(json['id']),
        title: _string(json['title']),
        pageIndex: _int(json['page']),
        totalPages: _int(json['total']),
        offset: _int(json['offset']),
        chapterIndex: _int(json['chapter']),
        chapterTitle: _string(json['chapter_title']),
        summary: _string(json['summary']),
        percent: _double(json['percent']),
        time: _string(json['time']),
      );
}

/// 书签存储（`SharedPreferences` 单键 JSON，按书名分 key）。
class BookmarkStore {
  const BookmarkStore(this._prefs);

  final SharedPreferences _prefs;

  String _key(String bookKey) => 'reader_bookmarks:$bookKey';

  /// 生成书签存储 key：优先用书籍 id，其次本地路径，最后用书源 id。
  ///
  /// `bookId` 为 `'0'` 或空串时视为「没有 id」（阅读页里未加入书架的书）。
  static String bookKey(String bookId, String sourceId, String path) {
    final String id = bookId.trim();
    if (id.isNotEmpty && id != '0') return 'id$id';
    if (path.trim().isNotEmpty) return 'p${path.trim()}';
    return 's${sourceId.trim()}';
  }

  Future<List<Bookmark>> load(String bookKey) async {
    final String? raw = _prefs.getString(_key(bookKey));
    if (raw == null || raw.isEmpty) return <Bookmark>[];
    try {
      final Object? decoded = jsonDecode(raw);
      if (decoded is! List) return <Bookmark>[];
      final List<Bookmark> result = <Bookmark>[];
      for (final Object? item in decoded) {
        if (item is Map) {
          result.add(Bookmark.fromJson(<String, dynamic>{
            for (final MapEntry<Object?, Object?> entry in item.entries) '${entry.key}': entry.value,
          }));
        }
      }
      return result;
    } catch (_) {
      return <Bookmark>[];
    }
  }

  Future<List<Bookmark>> save(String bookKey, List<Bookmark> bookmarks) async {
    final String raw = jsonEncode(<Object>[
      for (final Bookmark bookmark in bookmarks) bookmark.toJson(),
    ]);
    await _prefs.setString(_key(bookKey), raw);
    return bookmarks;
  }

  /// 已存在同 id 时返回 `null`（幂等，重复点书签不会重复添加）。
  static Bookmark? upsert(List<Bookmark> list, Bookmark bookmark) {
    for (int i = 0; i < list.length; i++) {
      if (list[i].id == bookmark.id) {
        return null;
      }
    }
    list.add(bookmark);
    return bookmark;
  }
}

String _string(Object? raw) => raw == null ? '' : '$raw';

int _int(Object? raw) {
  if (raw is int) return raw;
  if (raw is num) return raw.toInt();
  if (raw is String) return int.tryParse(raw.trim()) ?? 0;
  return 0;
}

double _double(Object? raw) {
  if (raw is num) return raw.toDouble();
  if (raw is String) return double.tryParse(raw.trim()) ?? 0;
  return 0;
}