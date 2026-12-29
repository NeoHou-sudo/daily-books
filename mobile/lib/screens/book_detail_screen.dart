import 'dart:async';
import 'dart:convert';

import 'package:flutter/material.dart';
import 'package:http/http.dart' as http;
import 'package:url_launcher/url_launcher.dart';

import '../core/taxonomy.dart' show authorsMatch;
import '../rust/native_bridge.dart';
import '../theme/app_theme.dart';
import '../widgets/book_rating.dart';
import '../widgets/cover_image.dart';
import '../widgets/download_wait.dart';
import '../widgets/feed_card.dart'
    show FeedItem, RatingDisplay, RatingSource, feedItemFromJson, feedTextOf, ratingDisplayOf;

/// 书籍详情页：推荐理由 + 豆瓣简介/出版信息 + 当当价格 + 从 Z-Library 下载。
///
/// 豆瓣与当当都是「尽力而为」：任一来源失败只影响对应区块，不阻塞其它内容。
class BookDetailScreen extends StatefulWidget {
  const BookDetailScreen({super.key, required this.item, this.bridge});

  final FeedItem item;
  final NativeBridge? bridge;

  @override
  State<BookDetailScreen> createState() => _BookDetailScreenState();
}

class _BookDetailScreenState extends State<BookDetailScreen> {
  static const String _ua =
      'Mozilla/5.0 (Linux; Android 13; Pixel 7) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/120.0.0.0 Mobile Safari/537.36';

  /// 豆瓣对手机 UA 会 302 到验证页，条目页要用桌面 UA + Referer。
  static const String _doubanUa =
      'Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/142.0.0.0 Safari/537.36';
  static const Map<String, String> _doubanHeaders = <String, String>{
    'User-Agent': _doubanUa,
    'Referer': 'https://book.douban.com/',
  };

  Map<String, dynamic> _douban = const <String, dynamic>{};
  Map<String, dynamic> _dangdang = const <String, dynamic>{};
  bool _loadingDetail = true;
  String _doubanError = '';
  bool _downloading = false;
  String _downloadMsg = '';

  /// v3.10 AC4：在线试读（`books.zlib_info` 现取的签名链接，7 天过期不缓存）。
  bool _previewing = false;
  String _previewMsg = '';

  /// 今日下载额度（`zlib.status` 的 quota）：取不到时不显示，下载完成后刷新。
  Map<String, dynamic> _quota = const <String, dynamic>{};

  int? get _quotaRemaining {
    final Object? raw = _quota['remaining'];
    return raw is num ? raw.toInt() : null;
  }

  Future<void> _loadQuota() async {
    final NativeBridge? bridge = widget.bridge;
    if (bridge == null) return;
    try {
      final Map<String, dynamic> res = await bridge.call('zlib.status');
      if (!mounted || res['ok'] != true) return;
      final Object? quota = res['quota'];
      if (quota is Map) {
        setState(() => _quota = Map<String, dynamic>.from(quota));
      }
    } catch (_) {
      // 额度取不到不影响详情页。
    }
  }

  /// 引擎返回的完整简介（`books.detail` 的 `summary`），优先于页面抓取。
  String _summary = '';
  /// 引擎返回的豆瓣短评（`books.detail` 的 `reviews`）。
  List<Map<String, dynamic>> _reviews = const <Map<String, dynamic>>[];

  /// 豆瓣有条目（有简介 / 短评 / 评分 / 出版信息之一就算）；v3.8 AC5。
  bool _foundDouban = false;

  /// 详情页底部「相似书籍」（v3.8 AC8）。
  List<Map<String, dynamic>> _related = const <Map<String, dynamic>>[];
  bool _loadingRelated = true;

  String get _title => widget.item.title;
  /// 豆瓣条目地址：优先用书单里的「豆瓣」购买链接，其次用卡片自带的条目地址。
  ///
  /// v3.8：只认 `book.douban.com/subject` 的地址。Z-Library 搜索卡片的 `url` 是
  /// Z-Library 自己的详情页地址，以前会被当成豆瓣条目去抓，结果永远「没找到豆瓣条目」；
  /// 不是豆瓣地址就交给 [_lookupDoubanUrl] 按书名 + 作者去豆瓣搜。
  String get _doubanUrl {
    final Object? links = widget.item.raw['buy_links'];
    if (links is List) {
      for (final Object? raw in links) {
        if (raw is Map) {
          final String url = feedTextOf(raw['url']);
          if (url.contains('book.douban.com/subject')) return url;
        }
      }
    }
    final String url = feedTextOf(widget.item.raw['url']);
    if (url.contains('book.douban.com/subject')) return url;
    return '';
  }

  /// 没有豆瓣条目地址时，用 subject_suggest 查一条。
  ///
  /// Z-Library 的中文书名常带英文副标题（「挽救计划 = Project Hail Mary」），
  /// 整串查不到时去掉等号/冒号后面的部分再查一次。
  Future<String> _lookupDoubanUrl() async {
    final String full = _title.trim();
    String url = await _suggestDoubanUrl(full);
    if (url.isEmpty) {
      final String head = full
          .split(RegExp(r'[=＝:：]'))
          .first
          .trim();
      if (head.isNotEmpty && head != full) {
        url = await _suggestDoubanUrl(head);
      }
    }
    return url;
  }

  /// v3.8 AC4：书名相同、作者不同时按作者挑；作者对不上就不认（不张冠李戴）。
  Future<String> _suggestDoubanUrl(String query) async {
    if (query.isEmpty) return '';
    try {
      final http.Response r = await http
          .get(
            Uri.parse(
                'https://book.douban.com/j/subject_suggest?q=${Uri.encodeComponent(query)}'),
            headers: _doubanHeaders,
          )
          .timeout(const Duration(seconds: 8));
      if (r.statusCode != 200) {
        _doubanError = '豆瓣搜索建议 HTTP ${r.statusCode}';
        return '';
      }
      final Object? data = jsonDecode(utf8.decode(r.bodyBytes, allowMalformed: true));
      if (data is! List) return '';
      final List<Map<String, dynamic>> books = data
          .whereType<Map>()
          .map((Map m) => Map<String, dynamic>.from(m))
          .where((Map<String, dynamic> m) =>
              feedTextOf(m['url']).contains('book.douban.com/subject'))
          .toList();
      if (books.isEmpty) return '';
      final String author = widget.item.author.trim();
      Map<String, dynamic>? pick;
      if (author.isNotEmpty) {
        for (final Map<String, dynamic> book in books) {
          final String a = feedTextOf(book['author_name']);
          if (a.isNotEmpty && authorsMatch(author, a)) {
            pick = book;
            break;
          }
        }
        // 只有一条且没写作者：接受；否则宁可不要，也不给错的书。
        if (pick == null &&
            books.length == 1 &&
            feedTextOf(books.first['author_name']).isEmpty) {
          pick = books.first;
        }
      } else {
        pick = books.first;
      }
      if (pick != null) return feedTextOf(pick['url']);
    } catch (e) {
      _doubanError = '豆瓣搜索建议请求失败：$e';
    }
    return '';
  }
  String get _abstract => feedTextOf(widget.item.raw['abstract']);
  String get _note => feedTextOf(widget.item.raw['note']);

  @override
  void initState() {
    super.initState();
    _loadDetail();
    _loadQuota();
    _loadRelated();
    _loadRating();
  }

  /// 相似书籍：同作者 / 同标签 / 同类型优先（引擎 `books.related`，本地豆瓣池）。
  Future<void> _loadRelated() async {
    final NativeBridge? bridge = widget.bridge;
    if (bridge == null) {
      if (mounted) setState(() => _loadingRelated = false);
      return;
    }
    try {
      final Map<String, dynamic> res = await bridge.call(
        'books.related',
        <String, dynamic>{
          'title': _title,
          'author': widget.item.author,
          'limit': 10,
        },
      );
      if (!mounted) return;
      final Object? items = res['ok'] == true ? res['items'] : null;
      final List<Map<String, dynamic>> engine = items is List
          ? items
              .whereType<Map>()
              .map((Map m) => Map<String, dynamic>.from(m))
              .toList()
          : const <Map<String, dynamic>>[];
      setState(() {
        // 引擎（本地豆瓣池）没找到时，保留已从豆瓣页面拿到的「喜欢读的人也喜欢」。
        if (engine.isNotEmpty || _related.isEmpty) _related = engine;
        _loadingRelated = false;
      });
    } catch (_) {
      if (mounted) setState(() => _loadingRelated = false);
    }
  }

  /// v3.10：我在书架上给这本书的评分（`bookshelf.list` 的 user_rating / rating_set）。
  ///
  /// `null` = 评分功能不可用（旧引擎没有 `books.rate`），整个区块隐藏。
  RatingPreload? _rating;

  /// 读书架条目，按书名 + 作者找到这本书的评分；没入架的书按「未评分」显示。
  Future<void> _loadRating() async {
    final NativeBridge? bridge = widget.bridge;
    if (bridge == null) {
      return;
    }
    try {
      final Map<String, dynamic> res = await bridge.call('bookshelf.list');
      if (!mounted) return;
      final Object? items = res['ok'] == true ? res['items'] : null;
      Map<String, dynamic>? pick;
      if (items is List) {
        for (final Object? raw in items) {
          if (raw is! Map) continue;
          final Map<String, dynamic> entry = Map<String, dynamic>.from(raw);
          final String title = feedTextOf(entry['title']);
          if (title.isEmpty || title != _title) continue;
          final String author = feedTextOf(entry['author']);
          if (author.isNotEmpty && widget.item.author.isNotEmpty) {
            if (!authorsMatch(widget.item.author, author)) continue;
          }
          pick = entry;
          break;
        }
      }
      setState(() {
        _rating = ratingPreloadOf(pick);
      });
    } catch (_) {
      // 书架读不到时不显示评分区块，不影响详情页其它内容。
    }
  }

  Future<void> _loadDetail() async {
    setState(() => _loadingDetail = true);
    Map<String, dynamic> douban = const <String, dynamic>{};
    Map<String, dynamic> dangdang = const <String, dynamic>{};
    try {
      final List<Future<void>> jobs = <Future<void>>[];
      String subjectUrl = _doubanUrl;
      if (subjectUrl.isEmpty) {
        subjectUrl = await _lookupDoubanUrl();
      }
      if (subjectUrl.startsWith('http')) {
        jobs.add(http
            .get(Uri.parse(subjectUrl), headers: _doubanHeaders)
            .timeout(const Duration(seconds: 10))
            .then((http.Response r) {
          if (r.statusCode == 200) {
            douban = _parseDouban(utf8.decode(r.bodyBytes, allowMalformed: true));
            if (douban['found'] == true) _foundDouban = true;
          } else {
            _doubanError = '豆瓣条目 HTTP ${r.statusCode}';
          }
        }).catchError((Object e) {
          _doubanError = '豆瓣条目请求失败：$e';
        }));
      }
      jobs.add(http
          .get(
            Uri.parse('https://search.dangdang.com/?key=${Uri.encodeComponent(_title)}'),
            headers: <String, String>{'User-Agent': _ua},
          )
          .timeout(const Duration(seconds: 10))
          .then((http.Response r) {
        if (r.statusCode == 200) {
          dangdang = _parseDangdang(utf8.decode(r.bodyBytes, allowMalformed: true));
        }
      }).catchError((Object _) {}));
      // 引擎缓存里的完整简介与短评（失败不影响页面）。
      jobs.add(_loadEngineContent(subjectUrl));
      await Future.wait(jobs);
    } catch (_) {
      // 详情抓取失败不阻塞页面。
    }
    if (!mounted) return;
    setState(() {
      _douban = douban;
      _dangdang = dangdang;
      _loadingDetail = false;
      // 本地豆瓣池里没有这本书（例如 Z-Library 搜索结果）时，用豆瓣条目页自带的
      // 「喜欢读"X"的人也喜欢」当相似书籍。
      final Object? related = douban['related'];
      if (_related.isEmpty && related is List && related.isNotEmpty) {
        _related = related
            .whereType<Map>()
            .map((Map m) => Map<String, dynamic>.from(m))
            .toList();
        _loadingRelated = false;
      }
    });
  }

  /// 从引擎读完整简介与短评（`books.detail`）：缓存命中就不联网。
  Future<void> _loadEngineContent(String url) async {
    final NativeBridge? bridge = widget.bridge;
    if (bridge == null) return;
    if (!url.startsWith('http')) return;
    try {
      final Map<String, dynamic> res = await bridge.call(
        'books.detail',
        <String, dynamic>{'title': _title, 'url': url, 'author': widget.item.author},
      );
      if (res['ok'] != true) return;
      final String summary = '${res['summary'] ?? ''}'.trim();
      if (summary.isNotEmpty) _summary = summary;
      // 引擎缓存里的豆瓣评分与评分人数（v3.4：`books.detail` 的 douban.rating /
      // douban.votes），拿不到时仍可用页面抓取的结果。
      final Object? rawDouban = res['douban'];
      if (rawDouban is Map) {
        final Map<String, dynamic> douban = Map<String, dynamic>.from(rawDouban);
        _engineDoubanRating = _numOf(douban['rating']);
        final double? votes = _numOf(douban['votes']);
        if (votes != null && votes > 0) _engineDoubanVotes = votes.toInt();
        if (douban['found'] == true) _foundDouban = true;
      }
      final Object? raw = res['reviews'];
      if (raw is List) {
        _reviews = raw
            .whereType<Map>()
            .map((Map e) => Map<String, dynamic>.from(e))
            .toList();
        if (_reviews.isNotEmpty) _foundDouban = true;
      }
    } catch (_) {
      // 引擎没有 books.detail 或调用失败：只用页面抓取的内容。
    }
  }

  /// 引擎缓存里的豆瓣评分（10 分制）与评分人数（`books.detail` 的 douban.rating / douban.votes）。
  double? _engineDoubanRating;
  int _engineDoubanVotes = 0;

  static double? _numOf(Object? raw) => raw is num ? raw.toDouble() : null;

  static String _stripTags(String html) => stripBookHtml(html);

  static String _infoField(String info, String label) => bookInfoField(info, label);

  static Map<String, dynamic> _parseDouban(String html) => parseDoubanHtml(html);

  static Map<String, dynamic> _parseDangdang(String html) => parseDangdangHtml(html);

  // ---------------------------------------------------------------- 下载

  /// v3.10 AC4：在线试读 —— 每次点都重新现取 Z-Library 的签名链接（7 天过期），
  /// 在 App 内 WebView 打开 LITERA Reader。取不到链接只提示，不留空 WebView。
  Future<void> _openZlibPreview() async {
    final NativeBridge? bridge = widget.bridge;
    if (bridge == null) {
      _snack('需要本机引擎才能在线试读');
      return;
    }
    if (_previewing) return;
    setState(() {
      _previewing = true;
      _previewMsg = '正在获取试读链接…';
    });
    try {
      final Map<String, dynamic> info = await bridge.call('books.zlib_info', <String, dynamic>{
        'title': _title,
        'author': widget.item.author,
      });
      if (!mounted) return;
      final String? reader = info['ok'] == true
          ? (info['reader_url'] is String ? info['reader_url'] as String : null)
          : null;
      if (reader == null || reader.trim().isEmpty) {
        setState(() => _previewMsg = '没有拿到试读链接（这本书可能不支持在线试读）');
        _snack('没有拿到试读链接');
        return;
      }
      await _launchInWebView(reader.trim());
    } catch (e) {
      if (mounted) setState(() => _previewMsg = '获取试读链接失败：$e');
    } finally {
      if (mounted) setState(() => _previewing = false);
    }
  }

  /// v3.10 AC4：在 App 内打开试读链接（WebView 走系统浏览器内核，链接不外泄给第三方）。
  Future<void> _launchInWebView(String url) async {
    final Uri uri = Uri.parse(url);
    // 试读链接带签名（7 天过期），用平台默认浏览器内核打开；失败给中文提示。
    final bool ok = await launchUrl(uri, mode: LaunchMode.inAppWebView);
    if (!ok) {
      _snack('打不开试读页面');
      return;
    }
    if (mounted) setState(() => _previewMsg = '');
  }

  /// 从 Z-Library 下载：一次 `bookshelf.add{download: true}` 入架并排队下载（AC6），
  /// 再轮询 `job_id`；成功 / 失败由引擎结果决定，失败不进书架也不显示成功。
  Future<void> _downloadFromZlib() async {
    final NativeBridge? bridge = widget.bridge;
    if (bridge == null) {
      _snack('需要本机引擎才能下载');
      return;
    }
    if (_downloading) return;
    setState(() {
      _downloading = true;
      _downloadMsg = '正在检查 Z-Library 登录状态…';
    });
    try {
      final Map<String, dynamic> status = await bridge.call('zlib.status');
      if (status['ok'] != true || status['configured'] != true) {
        _snack('还没有登录 Z-Library，请先到「我的 → Z-Library」登录');
        setState(() => _downloadMsg = '');
        return;
      }
      final Object? quota = status['quota'];
      if (quota is Map && mounted) {
        setState(() => _quota = Map<String, dynamic>.from(quota));
      }
      setState(() => _downloadMsg = '正在下载《$_title》…');
      final Map<String, dynamic> addParams = <String, dynamic>{
        'title': _title,
        'author': widget.item.author,
        'cover': widget.item.cover,
        'category': widget.item.category,
        'status': 'want',
        'download': true,
      };
      _attachPrice(addParams);
      final Map<String, dynamic> added =
          await bridge.call('bookshelf.add', addParams);
      if (!mounted) return;
      if (added['ok'] != true) {
        setState(() => _downloadMsg = '下载失败：${added['error'] ?? '未知错误'}');
        _snack('下载失败：${added['error'] ?? '未知错误'}');
        return;
      }
      final String jobId = '${added['job_id'] ?? ''}';
      if (jobId.isEmpty) {
        // v3.11 AC2：引擎没排上队时回传具体原因（额度用完 / 未登录等）。
        final String downloadError = '${added['download_error'] ?? ''}'.trim();
        if (downloadError.isNotEmpty) {
          setState(() => _downloadMsg = '已加入书架，但没开始下载：$downloadError');
          _snack('已加入书架，但没开始下载：$downloadError');
        } else {
          // 额度用尽 / 未配置下载：书已进书架，但引擎没有排队下载。
          setState(() => _downloadMsg = '已加入书架，但没有开始下载（今日额度可能已用尽）');
          _snack('已加入书架');
        }
        await _loadQuota();
        return;
      }
      final DownloadPoll poll = await waitDownload(
        bridge,
        jobId: jobId,
        title: _title,
        onTick: (String message) {
          if (mounted) setState(() => _downloadMsg = message);
        },
        isCancelled: () => !mounted,
      );
      if (!mounted || poll.state == 'cancelled') return;
      if (poll.state == 'done' && poll.ok) {
        final String file = '${poll.result?['file'] ?? ''}';
        setState(() => _downloadMsg =
            file.isEmpty ? '已下载并加入书架' : '已下载并加入书架：$file');
        _snack('已下载并加入书架，可在「书架」里阅读');
        // 下载完成后刷新额度显示（AC7）。
        await _loadQuota();
      } else if (poll.state == 'timeout') {
        setState(() => _downloadMsg = '下载超时，请稍后在 Z-Library 页面查看');
      } else {
        final String reason = poll.error ?? '下载失败';
        setState(() => _downloadMsg = '下载失败：$reason');
        _snack('下载失败：$reason');
      }
    } catch (e) {
      if (mounted) setState(() => _downloadMsg = '下载出错：$e');
    } finally {
      if (mounted) setState(() => _downloading = false);
    }
  }

  /// 下载时把书价一起写进书架：豆瓣定价优先，取不到用当当价。
  /// 两个来源都没有价格时不传 price，由「补全书价」以后再补。
  void _attachPrice(Map<String, dynamic> addParams) {
    final double? doubanPrice = parsePriceOf(_douban['price']);
    if (doubanPrice != null) {
      addParams['price'] = doubanPrice;
      addParams['price_source'] = 'douban';
      return;
    }
    final double? dangdangPrice = parsePriceOf(_dangdang['price']);
    if (dangdangPrice != null) {
      addParams['price'] = dangdangPrice;
      addParams['price_source'] = 'dangdang';
    }
  }

  Future<void> _openUrl(String url) async {
    if (url.isEmpty) return;
    final Uri? uri = Uri.tryParse(url);
    if (uri == null) return;
    if (!await launchUrl(uri, mode: LaunchMode.externalApplication)) {
      _snack('打不开链接');
    }
  }

  void _snack(String text) {
    if (!mounted) return;
    ScaffoldMessenger.of(context).showSnackBar(SnackBar(content: Text(text)));
  }

  @override
  Widget build(BuildContext context) {
    final FeedItem item = widget.item;
    final String publisher = feedTextOf(_douban['publisher']);
    final String pubdate = feedTextOf(_douban['pubdate']);
    final String pages = feedTextOf(_douban['pages']);
    final String price = feedTextOf(_douban['price']);
    final String isbn = feedTextOf(_douban['isbn']);
    final String ddPrice = feedTextOf(_dangdang['price']);
    final String ddUrl = feedTextOf(_dangdang['url']);
    // 三个评分口径分开显示（都标来源）：
    // 豆瓣 10 分制（引擎缓存 douban.rating 优先，其次页面抓到的 v:average，再次卡片自带的豆瓣分）；
    // 评分人数 douban.votes；zlib 5 分制（v3.10：只有卡片本来就是 Z-Library 评分时才显示，
    // 不然豆瓣来源的 9.0 会被误标成「zlib 9.0」）。
    final RatingDisplay cardRating = ratingDisplayOf(item.raw);
    final double? doubanRating = _engineDoubanRating ??
        (_douban['rating'] is num ? (_douban['rating'] as num).toDouble() : null) ??
        (cardRating.source == RatingSource.douban ? cardRating.value : null);
    final int doubanVotes = _engineDoubanVotes;
    final double? zlibRating =
        cardRating.source == RatingSource.zlib ? cardRating.value : null;
    return Scaffold(
      backgroundColor: kPaper,
      appBar: AppBar(title: const Text('书籍详情')),
      body: ListView(
        padding: const EdgeInsets.fromLTRB(16, 8, 16, 28),
        children: <Widget>[
          Row(
            crossAxisAlignment: CrossAxisAlignment.start,
            children: <Widget>[
              SizedBox(
                width: 108,
                child: AspectRatio(
                  aspectRatio: 3 / 4,
                  child: CoverImage(
                    src: item.cover,
                    title: item.title,
                    author: item.author,
                    category: item.category,
                    radius: 8,
                    shadows: true,
                    bridge: widget.bridge,
                  ),
                ),
              ),
              const SizedBox(width: 14),
              Expanded(
                child: Column(
                  crossAxisAlignment: CrossAxisAlignment.start,
                  children: <Widget>[
                    Text(item.title,
                        style: TextStyle(
                            fontSize: 18, fontWeight: FontWeight.w700, color: kInk, height: 1.3)),
                    const SizedBox(height: 6),
                    Text(item.author.isEmpty ? '未知作者' : item.author,
                        style: TextStyle(fontSize: 13, color: kMuted)),
                    const SizedBox(height: 8),
                    Wrap(
                      spacing: 6,
                      runSpacing: 6,
                      children: <Widget>[
                        if (doubanRating != null && doubanRating > 0) ...<Widget>[
                          _chip('豆瓣 ${doubanRating.toStringAsFixed(1)}'),
                          if (doubanVotes > 0) _chip('$doubanVotes 人评价'),
                        ],
                        if (zlibRating != null && zlibRating > 0)
                          _chip('zlib ${zlibRating.toStringAsFixed(1)}'),
                        if (item.category.isNotEmpty) _chip(item.category),
                        if (pubdate.isNotEmpty) _chip(pubdate),
                      ],
                    ),
                    if (_abstract.isNotEmpty) ...<Widget>[
                      const SizedBox(height: 8),
                      Text(_abstract,
                          style: TextStyle(fontSize: 12, color: kMuted, height: 1.5)),
                    ],
                  ],
                ),
              ),
            ],
          ),
          const SizedBox(height: 16),
          if (item.why.isNotEmpty)
            _block('推荐理由', <Widget>[
              if (item.whySource == 'llm') ...<Widget>[
                _llmMark(),
                const SizedBox(height: 6),
              ],
              Text(item.why, style: TextStyle(fontSize: 13, color: kInk, height: 1.7)),
            ]),
          // 有真实简介时不再显示模板推荐语（编辑推荐）。
          if (_note.isNotEmpty && _realIntro().isEmpty)
              _block('编辑推荐', <Widget>[
                Text(_note, style: TextStyle(fontSize: 13, color: kInk, height: 1.7)),
              ]),
          // v3.10：我的评分（评分按书架条目存，所以只有已入架的书才能打分）。
          if (_rating != null)
            _block('我的评分', <Widget>[
              if (_rating!.bookId > 0)
                BookRating(
                  key: const ValueKey<String>('detail-my-rating'),
                  bookId: _rating!.bookId,
                  ratingSet: _rating!.ratingSet,
                  userRating: _rating!.userRating,
                  onChanged: _loadRating,
                )
              else
                Text(
                  '这本书还没加入书架，加入书架后才能评分。',
                  style: TextStyle(fontSize: 12.5, color: kMuted, height: 1.6),
                ),
            ]),
          _block('简介', <Widget>[
            if (_loadingDetail)
              Row(children: <Widget>[
                const SizedBox(
                    width: 14,
                    height: 14,
                    child: CircularProgressIndicator(strokeWidth: 2, color: kPrimary)),
                const SizedBox(width: 8),
                Text('正在获取豆瓣简介…', style: TextStyle(fontSize: 12, color: kMuted)),
              ])
            else
              Text(
                _realIntro().isEmpty
                    ? (_foundDouban
                        // v3.8 AC5：有条目（有短评 / 评分 / 出版信息）只是豆瓣没收录简介。
                        ? '豆瓣没有收录这本书的简介'
                        : (_doubanError.isNotEmpty
                            ? '简介获取失败：$_doubanError'
                            : '没有找到这本书的豆瓣条目，暂时看不到简介与短评'))
                    : _realIntro(),
                style: TextStyle(
                    fontSize: 13,
                    color: _realIntro().isEmpty ? kMuted : kInk,
                    height: 1.75),
              ),
          ]),
          _block('豆瓣短评', <Widget>[
            if (_reviews.isEmpty)
              Text('豆瓣还没有短评',
                  style: TextStyle(fontSize: 12.5, color: kMuted, height: 1.6))
            else
              ..._reviews.asMap().entries.map((MapEntry<int, Map<String, dynamic>> e) {
                final Map<String, dynamic> review = e.value;
                final String author = '${review['author'] ?? ''}'.trim();
                final double? rating = review['rating'] is num
                    ? (review['rating'] as num).toDouble()
                    : null;
                final int votes = review['votes'] is num
                    ? (review['votes'] as num).toInt()
                    : 0;
                final String date = '${review['date'] ?? ''}'.trim();
                final String text = '${review['text'] ?? ''}'.trim();
                final String header = [
                  author.isEmpty ? '豆瓣网友' : author,
                  if (rating != null) ratingLabel(rating),
                  if (votes > 0) '有用 $votes',
                  if (date.isNotEmpty) date,
                ].where((String s) => s.isNotEmpty).join(' · ');
                return Padding(
                  padding: EdgeInsets.only(
                      bottom: e.key == _reviews.length - 1 ? 0 : 10),
                  child: Column(
                    crossAxisAlignment: CrossAxisAlignment.start,
                    children: <Widget>[
                      Text(header,
                          style:
                              TextStyle(fontSize: 11.5, color: kMuted, height: 1.5)),
                      const SizedBox(height: 3),
                      Text(
                        text.isEmpty ? '（短评内容为空）' : text,
                        style: TextStyle(fontSize: 12.5, color: kInk, height: 1.6),
                      ),
                    ],
                  ),
                );
              }),
          ]),
          _block('出版信息', <Widget>[
            _kv('出版社', publisher),
            _kv('出版年', pubdate),
            _kv('页数', pages),
            _kv('定价', price),
            _kv('ISBN', isbn),
          ]),
          _block('价格', <Widget>[
            if (ddPrice.isNotEmpty)
              Row(
                children: <Widget>[
                  Text('当当 ', style: TextStyle(fontSize: 13, color: kMuted)),
                  Text(ddPrice,
                      style: TextStyle(
                          fontSize: 18, color: kPrimary, fontWeight: FontWeight.w700)),
                  const SizedBox(width: 10),
                  if (ddUrl.isNotEmpty)
                    TextButton(
                      onPressed: () => _openUrl(ddUrl),
                      child: const Text('去当当购买'),
                    ),
                ],
              )
            else
              Text(_loadingDetail ? '正在查询当当价格…' : '当当暂时没有查到价格',
                  style: TextStyle(fontSize: 12, color: kMuted)),
          ]),
          const SizedBox(height: 8),
          Row(
            children: <Widget>[
              // v3.10 AC4：在线试读（Z-Library LITERA Reader，App 内 WebView 打开）。
              Expanded(
                flex: 2,
                child: FilledButton.icon(
                  onPressed: _downloading ? null : _downloadFromZlib,
                  icon: _downloading
                      ? const SizedBox(
                          width: 16,
                          height: 16,
                          child: CircularProgressIndicator(strokeWidth: 2, color: Colors.white))
                      : const Icon(Icons.download_rounded, size: 18),
                  label: Text(_downloading ? '下载中…' : '从 Z-Library 下载'),
                ),
              ),
              const SizedBox(width: 10),
              Expanded(
                child: OutlinedButton.icon(
                  onPressed: _previewing || _downloading ? null : _openZlibPreview,
                  style: OutlinedButton.styleFrom(foregroundColor: kInk),
                  icon: _previewing
                      ? SizedBox(
                          width: 16,
                          height: 16,
                          child: CircularProgressIndicator(strokeWidth: 2, color: kInk))
                      : const Icon(Icons.preview_rounded, size: 18),
                  label: Text(_previewing ? '正在打开…' : '在线试读'),
                ),
              ),
              if (_doubanUrl.isNotEmpty) ...<Widget>[
                const SizedBox(width: 10),
                OutlinedButton(
                  onPressed: () => _openUrl(_doubanUrl),
                  child: const Text('豆瓣'),
                ),
              ],
            ],
          ),
          if (_previewMsg.isNotEmpty) ...<Widget>[
            const SizedBox(height: 8),
            Text(_previewMsg, style: TextStyle(fontSize: 12, color: kMuted, height: 1.5)),
          ],
          if (_quotaRemaining != null) ...<Widget>[
            const SizedBox(height: 6),
            Text('今天还剩 $_quotaRemaining 本',
                style: TextStyle(fontSize: 12, color: kMuted)),
          ],
          if (_downloadMsg.isNotEmpty) ...<Widget>[
            const SizedBox(height: 10),
            Text(_downloadMsg, style: TextStyle(fontSize: 12, color: kMuted, height: 1.5)),
          ],
          const SizedBox(height: 4),
          _block('相似书籍', <Widget>[
            if (_loadingRelated)
              Row(
                children: <Widget>[
                  const SizedBox(
                      width: 14,
                      height: 14,
                      child: CircularProgressIndicator(strokeWidth: 2, color: kPrimary)),
                  const SizedBox(width: 8),
                  Text('正在找相似的书…', style: TextStyle(fontSize: 12, color: kMuted)),
                ],
              )
            else if (_related.isEmpty)
              Text('暂时没有找到相似的书', style: TextStyle(fontSize: 12.5, color: kMuted))
            else
              ..._related.map((Map<String, dynamic> book) {
                final String title = feedTextOf(book['title']);
                final String author = feedTextOf(book['author']);
                final String cover = feedTextOf(book['cover']);
                final double rating = book['douban_rating'] is num
                    ? (book['douban_rating'] as num).toDouble()
                    : 0.0;
                final String why = feedTextOf(book['why']);
                final String sub = <String>[
                  if (author.isNotEmpty) author,
                  if (rating > 0) '豆瓣 ${rating.toStringAsFixed(1)}',
                  if (why.isNotEmpty) why,
                ].join(' · ');
                return InkWell(
                  key: ValueKey<String>('detail-related-$title'),
                  borderRadius: BorderRadius.circular(8),
                  onTap: () => Navigator.of(context).push(
                    MaterialPageRoute<void>(
                      builder: (BuildContext context) => BookDetailScreen(
                        item: feedItemFromJson(book),
                        bridge: widget.bridge,
                      ),
                    ),
                  ),
                  child: Padding(
                    padding: const EdgeInsets.symmetric(vertical: 6),
                    child: Row(
                      children: <Widget>[
                        SizedBox(
                          width: 42,
                          height: 58,
                          child: CoverImage(
                            src: cover,
                            title: title,
                            author: author,
                            radius: 6,
                            shadows: false,
                            bridge: widget.bridge,
                          ),
                        ),
                        const SizedBox(width: 10),
                        Expanded(
                          child: Column(
                            crossAxisAlignment: CrossAxisAlignment.start,
                            children: <Widget>[
                              Text(title,
                                  maxLines: 2,
                                  overflow: TextOverflow.ellipsis,
                                  style: TextStyle(
                                      fontSize: 13,
                                      color: kInk,
                                      fontWeight: FontWeight.w600)),
                              if (sub.isNotEmpty) ...<Widget>[
                                const SizedBox(height: 2),
                                Text(sub,
                                    style: TextStyle(
                                        fontSize: 11, color: kMuted, height: 1.4)),
                              ],
                            ],
                          ),
                        ),
                        Icon(Icons.chevron_right_rounded, size: 18, color: kMuted),
                      ],
                    ),
                  ),
                );
              }),
          ]),
        ],
      ),
    );
  }

  /// 完整简介：优先用引擎给的 `summary`，没有就用页面抓到的豆瓣简介。
  String _realIntro() {
    final String summary = _summary.trim();
    if (summary.isNotEmpty) return summary;
    return feedTextOf(_douban['intro']);
  }

  /// 短评星级（1–5）→ 中文口径。
  static String ratingLabel(double rating) {
    if (rating >= 5) return '力荐';
    if (rating >= 3.5) return '推荐';
    return '还行';
  }

  Widget _chip(String text) => Container(
        padding: const EdgeInsets.symmetric(horizontal: 8, vertical: 3),
        decoration: BoxDecoration(
          color: kPrimary.withValues(alpha: 0.10),
          borderRadius: BorderRadius.circular(10),
        ),
        child: Text(text, style: TextStyle(fontSize: 11, color: kPrimary)),
      );

  /// 「AI 补充」小标记：推荐理由由大模型后台补写时显示（与桌面端一致）。
  Widget _llmMark() => Container(
        padding: const EdgeInsets.symmetric(horizontal: 6, vertical: 2),
        decoration: BoxDecoration(
          color: kPaper,
          borderRadius: BorderRadius.circular(6),
          border: Border.all(color: kLine),
        ),
        child: Text(
          'AI 补充',
          style: TextStyle(
              fontSize: 10, color: kPrimary, fontWeight: FontWeight.w600),
        ),
      );

  Widget _block(String title, List<Widget> children) => Container(
        margin: const EdgeInsets.only(bottom: 12),
        padding: const EdgeInsets.fromLTRB(14, 12, 14, 12),
        decoration: BoxDecoration(
          color: kCard,
          borderRadius: BorderRadius.circular(12),
        ),
        child: Column(
          crossAxisAlignment: CrossAxisAlignment.start,
          children: <Widget>[
            Text(title,
                style: TextStyle(
                    fontSize: 13, fontWeight: FontWeight.w700, color: kInk)),
            const SizedBox(height: 8),
            ...children,
          ],
        ),
      );

  Widget _kv(String key, String value) => Padding(
        padding: const EdgeInsets.only(bottom: 4),
        child: Row(
          crossAxisAlignment: CrossAxisAlignment.start,
          children: <Widget>[
            SizedBox(
              width: 64,
              child: Text(key, style: TextStyle(fontSize: 12, color: kMuted)),
            ),
            Expanded(
              child: Text(value.isEmpty ? '—' : value,
                  style: TextStyle(fontSize: 12.5, color: kInk, height: 1.5)),
            ),
          ],
        ),
      );
}

/// 去掉 HTML 标签并还原常见实体（供单测直接调用）。
String stripBookHtml(String html) {
  final String text = html.replaceAll(RegExp(r'<[^>]+>', dotAll: true), ' ');
  return text
      .replaceAll('&nbsp;', ' ')
      .replaceAll('&amp;', '&')
      .replaceAll('&lt;', '<')
      .replaceAll('&gt;', '>')
      .replaceAll('&quot;', '"')
      .replaceAll('&#39;', "'")
      .replaceAll(RegExp(r'\s+'), ' ')
      .trim();
}

/// 从豆瓣「标签: 值」信息块里取一个字段。
String bookInfoField(String info, String label) {
  final RegExpMatch? m = RegExp('$label[:：]?\\s*</span>\\s*(?:<[^>]+>\\s*)*([^<]+)',
          dotAll: true)
      .firstMatch(info);
  return m == null ? '' : stripBookHtml(m.group(1) ?? '');
}

/// 从价格文本里取出金额（元），供单测直接调用。
///
/// 认豆瓣定价（`23.00元` / `¥23.00`）与当当价（`¥71.00`）两种写法，
/// 也认不带货币符号的纯数字。取不到时返回 null（不猜）。
double? parsePriceOf(Object? raw) {
  if (raw == null) return null;
  final String text = '$raw';
  final RegExpMatch? match =
      RegExp(r'(\d+(?:\.\d+)?)').firstMatch(text);
  if (match == null) return null;
  return double.tryParse(match.group(1)!);
}

/// 解析豆瓣条目页（供单测直接调用）。
Map<String, dynamic> parseDoubanHtml(String html) {
  String first(String pattern) {
    final RegExpMatch? m = RegExp(pattern, dotAll: true, caseSensitive: false).firstMatch(html);
    return m == null ? '' : stripBookHtml(m.group(1) ?? '');
  }

  final String info =
      RegExp(r'<div id="info"[^>]*>(.*?)</div>\s*<div', dotAll: true).firstMatch(html)?.group(1) ?? '';
  final double? rating = double.tryParse(first(r'property="v:average"[^>]*>\s*([\d.]+)'));
  // 豆瓣有的书用「出版年」，有的用「出版时间」，两个都认。
  String pubdate = bookInfoField(info, '出版年');
  if (pubdate.isEmpty) pubdate = bookInfoField(info, '出版时间');
  // 简介：页面上可能有多个 <div class="intro">（第一个常是空的），取有内容且最长的那段。
  String intro = '';
  for (final RegExpMatch m in RegExp(
          r'<div class="intro">\s*(.*?)\s*</div>',
          dotAll: true,
          caseSensitive: false)
      .allMatches(html)) {
    final String text = stripBookHtml(m.group(1) ?? '');
    if (text.length > intro.length) intro = text;
  }
  final String publisher = bookInfoField(info, '出版社');
  final String isbn = bookInfoField(info, 'ISBN');
  final bool found = intro.isNotEmpty ||
      (rating != null && rating > 0) ||
      publisher.isNotEmpty ||
      isbn.isNotEmpty;
  // 「喜欢读"X"的人也喜欢」（豆瓣自己的相关推荐）：本地豆瓣池里没有这本书时当相似书籍。
  final List<Map<String, dynamic>> related = <Map<String, dynamic>>[];
  final int recStart = html.indexOf('id="db-rec-section"');
  if (recStart >= 0) {
    final String rec = html.substring(recStart);
    for (final RegExpMatch m in RegExp(
            r'<dl>.*?<a href="(https://book\.douban\.com/subject/\d+/?)[^"]*"[^>]*>\s*<img[^>]*src="([^"]+)"[^>]*/>.*?<a href="https://book\.douban\.com/subject/\d+/?[^"]*"[^>]*>\s*([^<]+?)\s*</a>(?:\s*<span class="subject-rate">\s*([\d.]+)\s*</span>)?',
            dotAll: true)
        .allMatches(rec)) {
      final String relatedTitle = stripBookHtml(m.group(3) ?? '');
      if (relatedTitle.isEmpty) continue;
      final double relatedRating = double.tryParse(m.group(4) ?? '') ?? 0.0;
      related.add(<String, dynamic>{
        'title': relatedTitle,
        'author': '',
        'cover': m.group(2) ?? '',
        'url': m.group(1),
        'rating': relatedRating,
        'douban_rating': relatedRating,
        'source': 'douban',
        'source_label': '相似书籍',
        'why': '喜欢读这本书的人也喜欢',
        'why_source': 'template',
      });
    }
  }
  return <String, dynamic>{
    'rating': rating,
    'intro': intro,
    'publisher': publisher,
    'pubdate': pubdate,
    'pages': bookInfoField(info, '页数'),
    'isbn': isbn,
    'price': bookInfoField(info, '定价'),
    'found': found,
    'related': related,
  };
}

/// 解析当当搜索结果页，取第一本书的价格与链接（供单测直接调用）。
Map<String, dynamic> parseDangdangHtml(String html) {
  final RegExpMatch? price =
      RegExp(r'class="search_now_price"[^>]*>(?:&yen;|¥)\s*([\d.]+)').firstMatch(html);
  final RegExpMatch? link =
      RegExp(r'<p class="name"[^>]*>\s*<a[^>]*href="([^"]+)"[^>]*title="([^"]*)"').firstMatch(html);
  return <String, dynamic>{
    'price': price == null ? '' : '¥${price.group(1)}',
    'url': link?.group(1) ?? '',
    'title': link == null ? '' : stripBookHtml(link.group(2) ?? ''),
  };
}
