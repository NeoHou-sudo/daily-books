/// 与后端 JSON 对应的模型类（字段严格按 docs/API.md）。
///
/// 后端字段偶尔可能是 null、数字或字符串，所以这里统一用容错转换，
/// 避免因为一个字段类型不对就让整个页面报错。
library;

String _str(Object? value) {
  if (value == null) return '';
  return value.toString();
}

int _int(Object? value, [int fallback = 0]) {
  if (value is int) return value;
  if (value is num) return value.toInt();
  if (value is String) return int.tryParse(value.trim()) ?? fallback;
  return fallback;
}

double? _double(Object? value) {
  if (value is num) return value.toDouble();
  if (value is String) return double.tryParse(value.trim());
  return null;
}

List<Map<String, dynamic>> _mapList(Object? value) {
  if (value is! List) return const <Map<String, dynamic>>[];
  final List<Map<String, dynamic>> result = <Map<String, dynamic>>[];
  for (final Object? item in value) {
    if (item is Map<String, dynamic>) {
      result.add(item);
    } else if (item is Map) {
      result.add(<String, dynamic>{
        for (final MapEntry<Object?, Object?> entry in item.entries)
          entry.key.toString(): entry.value,
      });
    }
  }
  return result;
}

/// 文件大小：后端可能给字节数，也可能直接给 "3.2 MB" 这样的字符串。
String _sizeText(Object? value) {
  if (value == null) return '';
  if (value is String) return value;
  if (value is num) {
    double size = value.toDouble();
    if (size <= 0) return '';
    const List<String> units = <String>['B', 'KB', 'MB', 'GB'];
    int unit = 0;
    while (size >= 1024 && unit < units.length - 1) {
      size /= 1024;
      unit++;
    }
    return '${size.toStringAsFixed(unit == 0 ? 0 : 1)} ${units[unit]}';
  }
  return value.toString();
}

/// 购买/查询链接（豆瓣等）。
class BuyLink {
  const BuyLink({required this.name, required this.url});

  final String name;
  final String url;

  factory BuyLink.fromJson(Map<String, dynamic> json) {
    return BuyLink(name: _str(json['name']), url: _str(json['url']));
  }
}

/// 今日书单里的一本书。
class Book {
  const Book({
    required this.title,
    required this.author,
    required this.source,
    required this.sourceLabel,
    required this.category,
    required this.rating,
    required this.votes,
    required this.note,
    required this.why,
    required this.zlibUrl,
    required this.buyLinks,
    required this.meta,
    this.tags = const <Map<String, dynamic>>[],
    this.composite,
    this.summary = '',
    this.summarySource = '',
    this.reviews = const <Map<String, dynamic>>[],
    this.whySource = '',
    this.doubanUrl = '',
  });

  final String title;
  final String author;
  final String source;
  final String sourceLabel;
  final String category;
  final double? rating;
  final int votes;
  final String note;
  final String why;
  final String zlibUrl;
  final List<BuyLink> buyLinks;
  final String meta;
  final List<Map<String, dynamic>> tags;
  final double? composite;
  final String summary;
  final String summarySource;
  final List<Map<String, dynamic>> reviews;
  final String whySource;
  final String doubanUrl;

  bool get hasRealContent =>
      summary.trim().isNotEmpty || reviews.isNotEmpty;

  factory Book.fromJson(Map<String, dynamic> json) {
    return Book(
      title: _str(json['title']),
      author: _str(json['author']),
      source: _str(json['source']),
      sourceLabel: _str(json['source_label']),
      category: _str(json['category']),
      rating: _double(json['rating']),
      votes: _int(json['votes']),
      note: _str(json['note']),
      why: _str(json['why']),
      zlibUrl: _str(json['zlib_url']),
      buyLinks: _mapList(json['buy_links'])
          .map((Map<String, dynamic> item) => BuyLink.fromJson(item))
          .toList(growable: false),
      meta: _str(json['meta']),
      tags: _mapList(json['tags']),
      composite: _double(json['composite']),
      summary: _str(json['summary']),
      summarySource: _str(json['summary_source']),
      reviews: _mapList(json['reviews']),
      whySource: _str(json['why_source']),
      doubanUrl: _str(json['douban_url']),
    );
  }

  String get ratingText => rating == null ? '' : rating!.toStringAsFixed(1);

  String get authorLine {
    final List<String> parts = <String>[
      if (author.isNotEmpty) author,
      if (meta.isNotEmpty) meta,
    ];
    return parts.join(' · ');
  }
}

/// 线上书库目录里的一本书。
class CatalogBook {
  const CatalogBook({
    required this.title,
    required this.author,
    required this.category,
    required this.year,
    required this.publisher,
    required this.language,
    required this.fileExt,
    required this.rating,
    required this.filesize,
    required this.bookId,
    required this.zlibUrl,
  });

  final String title;
  final String author;
  final String category;
  final String year;
  final String publisher;
  final String language;
  final String fileExt;
  final double? rating;
  final String filesize;
  final String bookId;
  final String zlibUrl;

  factory CatalogBook.fromJson(Map<String, dynamic> json) {
    return CatalogBook(
      title: _str(json['title']),
      author: _str(json['author']),
      category: _str(json['category']),
      year: _str(json['year']),
      publisher: _str(json['publisher']),
      language: _str(json['language']),
      fileExt: _str(json['extension']),
      rating: _double(json['rating']),
      filesize: _sizeText(json['filesize']),
      bookId: _str(json['book_id']),
      zlibUrl: _str(json['zlib_url']),
    );
  }

  String get metaLine {
    final List<String> parts = <String>[
      if (author.isNotEmpty) author else '佚名',
      if (year.isNotEmpty) year,
      if (publisher.isNotEmpty) publisher,
      if (language.isNotEmpty) language,
    ];
    return parts.join(' · ');
  }
}

/// 目录分页结果。
class CatalogPage {
  const CatalogPage({
    required this.total,
    required this.page,
    required this.pageSize,
    required this.pages,
    required this.books,
  });

  final int total;
  final int page;
  final int pageSize;
  final int pages;
  final List<CatalogBook> books;

  factory CatalogPage.fromJson(Map<String, dynamic> json) {
    return CatalogPage(
      total: _int(json['total']),
      page: _int(json['page'], 1),
      pageSize: _int(json['page_size'], 24),
      pages: _int(json['pages'], 1),
      books: _mapList(json['books'])
          .map((Map<String, dynamic> item) => CatalogBook.fromJson(item))
          .toList(growable: false),
    );
  }
}

/// 目录标签（按数量降序，含「全部」）。
class TagCount {
  const TagCount({required this.tag, required this.count});

  final String tag;
  final int count;

  factory TagCount.fromJson(Map<String, dynamic> json) {
    return TagCount(tag: _str(json['tag']), count: _int(json['count']));
  }
}

/// Z-Library 每日下载额度。
class Quota {
  const Quota({
    required this.used,
    required this.limit,
    required this.remaining,
    required this.resetText,
    required this.checkedAt,
  });

  final int used;
  final int limit;
  final int remaining;
  final String resetText;
  final String checkedAt;

  factory Quota.fromJson(Map<String, dynamic> json) {
    final int used = _int(json['used']);
    final int limit = _int(json['limit']);
    final int remaining = json['remaining'] == null
        ? (limit - used < 0 ? 0 : limit - used)
        : _int(json['remaining']);
    return Quota(
      used: used,
      limit: limit,
      remaining: remaining,
      resetText: _str(json['reset_text']),
      checkedAt: _str(json['checked_at']),
    );
  }
}

/// 单本书的下载结果。
class DownloadResult {
  const DownloadResult({
    required this.ok,
    required this.title,
    required this.file,
    required this.fileExt,
    required this.rating,
    required this.size,
    required this.error,
    required this.seconds,
  });

  /// 注意：这是「这本书是否下载成功」，不是响应外层信封的 ok。
  final bool ok;
  final String title;
  final String file;
  final String fileExt;
  final double? rating;
  final String size;
  final String error;
  final int seconds;

  factory DownloadResult.fromJson(Map<String, dynamic> json) {
    return DownloadResult(
      ok: json['ok'] == true,
      title: _str(json['title']),
      file: _str(json['file']),
      fileExt: _str(json['ext']),
      rating: _double(json['rating']),
      size: _sizeText(json['size']),
      error: _str(json['error']),
      seconds: _int(json['seconds']),
    );
  }

  String get fileName {
    if (file.isEmpty) return '';
    final List<String> parts = file.split(RegExp(r'[\\/]'));
    return parts.isEmpty ? file : parts.last;
  }

  String get statusText {
    if (ok) {
      final List<String> parts = <String>[
        if (fileName.isNotEmpty) fileName,
        if (size.isNotEmpty) size,
      ];
      return parts.isEmpty ? '已保存到后端下载目录' : parts.join(' · ');
    }
    return error.isEmpty ? '下载失败' : error;
  }
}

/// 下载任务（创建后轮询它）。
class DownloadJob {
  const DownloadJob({
    required this.jobId,
    required this.state,
    required this.total,
    required this.finished,
    required this.results,
  });

  final String jobId;
  final String state;
  final int total;
  final int finished;
  final List<DownloadResult> results;

  factory DownloadJob.fromJson(Map<String, dynamic> json) {
    return DownloadJob(
      jobId: _str(json['job_id']),
      state: _str(json['state']),
      total: _int(json['total']),
      finished: _int(json['finished']),
      results: _mapList(json['results'])
          .map((Map<String, dynamic> item) => DownloadResult.fromJson(item))
          .toList(growable: false),
    );
  }

  bool get isRunning => state == 'running';
}

/// POST /api/download 的返回。
class DownloadStart {
  const DownloadStart({
    required this.jobId,
    required this.total,
    required this.remaining,
  });

  final String jobId;
  final int total;
  final int remaining;
}

/// GET /api/auth/status 的返回。
class AuthStatus {
  const AuthStatus({required this.initialised, required this.loggedIn});

  final bool initialised;
  final bool loggedIn;
}
