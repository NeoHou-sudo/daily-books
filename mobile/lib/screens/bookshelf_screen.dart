import 'dart:async';
import 'dart:io';

import 'package:file_selector/file_selector.dart';
import 'package:flutter/material.dart';
import 'package:path_provider/path_provider.dart';
import 'package:shared_preferences/shared_preferences.dart';

import '../config/config_store.dart';
import '../reader/legado_channel.dart';
import '../reader/ocr_channel.dart';
import '../reader/replace_rules.dart';
import '../reader/reader_theme.dart';
import '../rust/native_bridge.dart';
import '../theme/app_prefs.dart';
import '../theme/app_theme.dart';
import '../widgets/shelf_board.dart';
import '../widgets/info_pill.dart';
import '../widgets/tag_chip.dart';
import '../widgets/book_rating.dart';
import '../widgets/download_wait.dart' show QueueJob;
import '../widgets/feed_card.dart' show feedItemFromJson;
import 'achievements_screen.dart';
import 'book_detail_screen.dart';
import 'reader_screen.dart';

/// 开源阅读能解析的本地格式见 `../reader/legado_channel.dart` 的 `legadoFormats`。

/// `reader.legado_embed` 开关（默认开）。
/// 关掉时本地书回退到自带阅读器 —— 自带阅读器整体保留，也是在线书的阅读器。
Future<bool> legadoEmbedEnabled() async {
  try {
    final prefs = await SharedPreferences.getInstance();
    return prefs.getBool('reader.legado_embed') ?? true;
  } catch (_) {
    return true;
  }
}

/// 书架：分组 chips + 状态筛选 + 排序 + 搜索，支持批量操作与本地导入。
///
/// 数据全部来自 Rust 引擎（[NativeBridge]）；引擎不可用时显示提示并保留旧功能。
class BookshelfScreen extends StatefulWidget {
  const BookshelfScreen({super.key, this.bridge, this.onFindBook});

  final NativeBridge? bridge;

  /// v3.11 AC1：没文件没书源的书点开，「去搜书」跳到推荐页并填书名搜索。
  final void Function(String title)? onFindBook;

  @override
  State<BookshelfScreen> createState() => BookshelfScreenState();
}

class BookshelfScreenState extends State<BookshelfScreen> with WidgetsBindingObserver {
  static const Map<String, String> _statusLabels = <String, String>{
    'want': '想读',
    'reading': '在读',
    'finished': '读完',
    'dropped': '搁置',
  };

  static const Map<String, String> _sortLabels = <String, String>{
    'updated_at_desc': '最近阅读',
    'added_at_desc': '加入时间',
    'title_asc': '标题',
    'author_asc': '作者',
    'progress_desc': '阅读进度',
  };

  final TextEditingController _searchController = TextEditingController();

  List<Map<String, dynamic>> _items = const <Map<String, dynamic>>[];
  List<Map<String, dynamic>> _groups = const <Map<String, dynamic>>[];
  String _group = '';
  String _status = '';
  String _sortChoice = 'updated_at_desc';
  String _query = '';
  int _total = 0;
  bool _loading = true;
  bool _busy = false;
  String _error = '';

  /// 「阅读生涯」小卡片的数据；取不到就不显示这张卡片。
  Map<String, dynamic> _lifetime = const <String, dynamic>{};

  /// v3.11 AC1：当前下载队列里的任务（运行中 / 排队中）。
  ///
  /// 没文件没书源的书点开时用它判断「正在下载 / 排队第 N」，并给卡片状态 pill。
  /// 主键是「书名|作者」（小写）；引擎没给作者的任务放 `_queueNoAuthor`，按书名兜底。
  Map<String, QueueJob> _queueByKey = <String, QueueJob>{};
  Map<String, QueueJob> _queueNoAuthor = <String, QueueJob>{};

  bool _selectionMode = false;
  final Set<int> _selected = <int>{};

  /// 开源阅读的 ReadBookActivity 是另一个 Activity：读完返回、App 回到前台时，
  /// 用它唤醒 `_openLocalWithLegado` 里等着的「进度同步」（AC6）。
  Completer<void>? _legadoReturn;

  NativeBridge? get _bridge {
    final NativeBridge? bridge = widget.bridge;
    if (bridge == null || !bridge.available) return null;
    return bridge;
  }

  @override
  void initState() {
    super.initState();
    WidgetsBinding.instance.addObserver(this);
    if (_bridge != null) {
      _loadAll();
    } else {
      _loading = false;
    }
  }

  @override
  void dispose() {
    WidgetsBinding.instance.removeObserver(this);
    _searchController.dispose();
    super.dispose();
  }

  @override
  void didChangeAppLifecycleState(AppLifecycleState state) {
    if (state == AppLifecycleState.resumed) {
      final Completer<void>? waiter = _legadoReturn;
      if (waiter != null && !waiter.isCompleted) waiter.complete();
    }
  }

  String get _sortField {
    final int idx = _sortChoice.lastIndexOf('_');
    return idx <= 0 ? _sortChoice : _sortChoice.substring(0, idx);
  }

  String get _order => _sortChoice.endsWith('_asc') ? 'asc' : 'desc';

  /// 外部（切到书架栏位、导入完成）触发重新读取。
  Future<void> refresh() => _loadAll();

  Future<void> _loadAll() async {
    await _loadGroups();
    await _loadItems();
    await _loadLifetime();
    await _loadQueue();
  }

  Future<void> _refresh() async {
    await _loadGroups();
    await _loadItems();
    await _loadLifetime();
    await _loadQueue();
  }

  Future<void> _loadGroups() async {
    final NativeBridge? bridge = _bridge;
    if (bridge == null) return;
    final Map<String, dynamic> res = await bridge.call('bookshelf.groups');
    if (!mounted) return;
    if (res['ok'] == true && res['items'] is List) {
      final List<Map<String, dynamic>> groups = (res['items'] as List)
          .whereType<Map>()
          .map((Map e) => Map<String, dynamic>.from(e))
          .toList(growable: false);
      setState(() => _groups = groups);
    }
  }

  Future<void> _loadItems() async {
    final NativeBridge? bridge = _bridge;
    if (bridge == null) return;
    if (!_loading || _error.isNotEmpty) {
      setState(() {
        _loading = true;
        _error = '';
      });
    }
    final Map<String, dynamic> params = <String, dynamic>{
      'sort': _sortField,
      'order': _order,
    };
    if (_group.isNotEmpty) params['group'] = _group;
    if (_status.isNotEmpty) params['status'] = _status;
    if (_query.isNotEmpty) params['q'] = _query;
    final Map<String, dynamic> res = await bridge.call('bookshelf.list', params);
    if (!mounted) return;
    if (res['ok'] == true) {
      final List<Map<String, dynamic>> items = res['items'] is List
          ? (res['items'] as List)
              .whereType<Map>()
              .map((Map e) => Map<String, dynamic>.from(e))
              .toList()
          : <Map<String, dynamic>>[];
      setState(() {
        _items = items;
        _total = res['total'] is num ? (res['total'] as num).toInt() : items.length;
        _loading = false;
        _selected.removeWhere(
          (int id) => !items.any((Map<String, dynamic> e) => _intOf(e['id']) == id),
        );
        if (_selected.isEmpty) _selectionMode = false;
      });
    } else {
      setState(() {
        _error = '${res['error'] ?? '加载书架失败'}';
        _loading = false;
      });
    }
  }

  /// 书架顶部的「阅读生涯」小卡片数据；失败时清空，整张卡片不显示。
  Future<void> _loadLifetime() async {
    final NativeBridge? bridge = _bridge;
    if (bridge == null) return;
    final Map<String, dynamic> res = await bridge.call('stats.lifetime');
    if (!mounted) return;
    setState(() {
      _lifetime = res['ok'] == true ? res : const <String, dynamic>{};
    });
  }

  /// v3.11 AC1：读下载队列（`download.queue`），按书名记下运行中 / 排队中的任务。
  ///
  /// 失败不抛异常（取不到队列不影响书架显示）。
  Future<void> _loadQueue() async {
    final NativeBridge? bridge = _bridge;
    if (bridge == null) return;
    try {
      final Map<String, dynamic> res = await bridge.call('download.queue');
      if (!mounted || res['ok'] != true) return;
      final Map<String, QueueJob> byKey = <String, QueueJob>{};
      final Map<String, QueueJob> noAuthor = <String, QueueJob>{};
      // 只关心还在队列里的（运行中 / 排队中）；最近结束的不显示下载状态。
      for (final String key in const <String>['running', 'queued']) {
        final Object? raw = res[key];
        if (raw is! List) continue;
        for (final Object? item in raw) {
          if (item is! Map) continue;
          final QueueJob job =
              QueueJob.fromJson(Map<String, dynamic>.from(item));
          for (int i = 0; i < job.titles.length; i++) {
            final String title = job.titles[i].trim();
            if (title.isEmpty) continue;
            final String author =
                i < job.authors.length ? job.authors[i].trim() : '';
            if (author.isEmpty) {
              noAuthor[title.toLowerCase()] = job;
            } else {
              byKey[_queueKey(title, author)] = job;
            }
          }
        }
      }
      setState(() {
        _queueByKey = byKey;
        _queueNoAuthor = noAuthor;
      });
    } catch (_) {
      // 队列取不到不影响书架。
    }
  }

  void _openAchievements() {
    Navigator.of(context).push(MaterialPageRoute<void>(
      builder: (BuildContext context) => AchievementsScreen(bridge: widget.bridge),
    ));
  }

  /// 顶部小卡片：已读时长 / 读完本数 / 节约金额。
  Widget _buildLifetimeCard() {
    final Map<String, dynamic> stats = _lifetime;
    if (stats.isEmpty) return const SizedBox.shrink();
    final int seconds = _intOf(stats['total_seconds']);
    final int hours = seconds ~/ 3600;
    final int minutes = (seconds ~/ 60) % 60;
    final int finished = _intOf(stats['books_finished']);
    final double saved = _doubleOf(stats['money_saved']);
    return Padding(
      padding: const EdgeInsets.fromLTRB(12, 2, 12, 6),
      child: Material(
        color: Colors.transparent,
        child: InkWell(
          borderRadius: BorderRadius.circular(16),
          onTap: _openAchievements,
          child: Container(
            padding: const EdgeInsets.symmetric(horizontal: 14, vertical: 10),
            decoration: BoxDecoration(
              color: kCard,
              borderRadius: BorderRadius.circular(16),
              border: Border.all(color: kLine),
            ),
            child: Row(
              children: <Widget>[
                Icon(Icons.emoji_events_outlined, size: 20, color: kPrimary),
                const SizedBox(width: 10),
                Expanded(
                  child: Text(
                    '已读 $hours 小时$minutes 分 · 读完 $finished 本 · 节约 ¥${saved.toStringAsFixed(1)}',
                    style: TextStyle(fontSize: 13, color: kInk),
                    overflow: TextOverflow.ellipsis,
                  ),
                ),
                Text('查看', style: TextStyle(fontSize: 12, color: kMuted)),
                Icon(Icons.chevron_right, size: 18, color: kMuted),
              ],
            ),
          ),
        ),
      ),
    );
  }

  Future<void> _retryBridge() async {
    final NativeBridge? bridge = widget.bridge;
    if (bridge == null) {
      _showSnack('当前未配置 Rust 引擎');
      return;
    }
    setState(() {
      _loading = true;
      _error = '';
    });
    await bridge.init();
    if (!mounted) return;
    if (bridge.available) {
      await _loadAll();
    } else {
      setState(() => _loading = false);
      _showSnack(bridge.lastError.isEmpty ? '仍未连接到 Rust 引擎' : bridge.lastError);
    }
  }

  List<String> _allGroupNames() {
    final List<String> names = <String>[];
    for (final Map<String, dynamic> group in _groups) {
      final String name = _textOf(group['name']);
      if (name.isNotEmpty && !names.contains(name)) names.add(name);
    }
    if (_group.isNotEmpty && !names.contains(_group)) names.add(_group);
    return names;
  }

  List<String> _knownGroups() {
    final List<String> names = <String>['默认'];
    for (final String name in _allGroupNames()) {
      if (!names.contains(name)) names.add(name);
    }
    return names;
  }

  int _groupCount(String name) {
    for (final Map<String, dynamic> group in _groups) {
      if (_textOf(group['name']) == name) return _intOf(group['count']);
    }
    return 0;
  }

  int get _allCount {
    if (_groups.isEmpty) return _total;
    int sum = 0;
    for (final Map<String, dynamic> group in _groups) {
      sum += _intOf(group['count']);
    }
    return sum > 0 ? sum : _total;
  }

  void _selectGroup(String name) {
    if (_group == name) return;
    setState(() => _group = name);
    _loadItems();
  }

  void _selectStatus(String? value) {
    if (value == null || value == _status) return;
    setState(() => _status = value);
    _loadItems();
  }

  void _selectSort(String? value) {
    if (value == null || value == _sortChoice) return;
    setState(() => _sortChoice = value);
    _loadItems();
  }

  void _submitSearch() {
    final String q = _searchController.text.trim();
    setState(() => _query = q);
    _loadItems();
  }

  void _clearSearch() {
    _searchController.clear();
    if (_query.isEmpty) return;
    setState(() => _query = '');
    _loadItems();
  }

  // ------------------------------------------------------------ 选择与批量

  /// 长按一本书：开源阅读式操作菜单（继续阅读 / 详情 / 改评分 / 删除）。
  Future<void> _showBookActions(Map<String, dynamic> entry) async {
    final String title = _textOf(entry['title'], fallback: '未命名');
    final String author = _textOf(entry['author']);
    final RatingPreload rating = ratingPreloadOf(entry);
    // 本地 PDF + `reader.pdf_ocr` 开关开 → 显示「OCR 重排」（AC5）。
    final String format = _textOf(entry['format']).toLowerCase();
    final String filePath = _textOf(entry['file_path']);
    final bool isLocalPdf = filePath.isNotEmpty && format == 'pdf';
    final bool ocrOn = isLocalPdf && await ocrEnabled();
    final String? action = await showModalBottomSheet<String>(
      context: context,
      backgroundColor: kCard,
      shape: const RoundedRectangleBorder(
        borderRadius: BorderRadius.vertical(top: Radius.circular(16)),
      ),
      builder: (BuildContext sheet) => SafeArea(
        child: Column(
          mainAxisSize: MainAxisSize.min,
          children: <Widget>[
            Padding(
              padding: const EdgeInsets.fromLTRB(20, 16, 20, 8),
              child: Column(
                crossAxisAlignment: CrossAxisAlignment.start,
                children: <Widget>[
                  Text(title,
                      maxLines: 1,
                      overflow: TextOverflow.ellipsis,
                      style: TextStyle(
                          fontSize: 15,
                          fontWeight: FontWeight.w600,
                          color: kInk)),
                  if (author.isNotEmpty)
                    Padding(
                      padding: const EdgeInsets.only(top: 2),
                      child: Text(author,
                          style: TextStyle(fontSize: 12, color: kMuted)),
                    ),
                ],
              ),
            ),
            ListTile(
              leading: Icon(Icons.menu_book_outlined, color: kInk),
              title: const Text('继续阅读'),
              onTap: () => Navigator.of(sheet).pop('read'),
            ),
            ListTile(
              leading: Icon(Icons.info_outline, color: kInk),
              title: const Text('书籍详情'),
              onTap: () => Navigator.of(sheet).pop('info'),
            ),
            if (ocrOn)
              ListTile(
                leading: Icon(Icons.text_fields_rounded, color: kInk),
                title: const Text('OCR 重排'),
                onTap: () => Navigator.of(sheet).pop('ocr'),
              ),
            ListTile(
              leading: Icon(Icons.star_rounded, color: kInk),
              title: Text('改评分（当前：${_shelfRatingText(rating)}）'),
              onTap: () => Navigator.of(sheet).pop('rate'),
            ),
            ListTile(
              leading: Icon(Icons.delete_outline, color: kDanger),
              title: Text('从书架删除', style: TextStyle(color: kDanger)),
              onTap: () => Navigator.of(sheet).pop('delete'),
            ),
          ],
        ),
      ),
    );
    if (!mounted || action == null) return;
    if (action == 'read') {
      await _openBook(entry);
    } else if (action == 'info') {
      await _showBookInfo(entry);
    } else if (action == 'ocr') {
      await _startOcr(entry);
    } else if (action == 'rate') {
      await _showRatingDialog(entry, rating);
    } else if (action == 'delete') {
      await _deleteEntry(entry);
    }
  }

  Future<void> _showBookInfo(Map<String, dynamic> entry) async {
    final String title = _textOf(entry['title'], fallback: '未命名');
    final String author = _textOf(entry['author']);
    // v3.12 AC5：分组读 `group_name`（`group` 是筛选参数，表里没有这个列，读了恒空）。
    final String group = _textOf(entry['group_name'], fallback: '默认');
    final String file = _textOf(entry['file_path']);
    // v3.12 AC5：来源按实际显示 —— 有本地文件 →「本地文件」；有书源 →「在线书源」；都没有 →「未下载」。
    final String sourceId = _textOf(entry['source_id']);
    final String source = file.isNotEmpty
        ? '本地文件'
        : (sourceId.isNotEmpty ? '在线书源' : '未下载');
    final double percent = _percentOf(entry);
    // 本地 PDF + `reader.pdf_ocr` 开关开 → 详情里也有「OCR 重排」（AC5）。
    final bool isLocalPdf = file.isNotEmpty && _textOf(entry['format']).toLowerCase() == 'pdf';
    final bool ocrOn = isLocalPdf && await ocrEnabled();
    final String? action = await showDialog<String>(
      context: context,
      builder: (BuildContext dialog) => AlertDialog(
        title: Text(title, style: const TextStyle(fontSize: 16)),
        content: Column(
          mainAxisSize: MainAxisSize.min,
          crossAxisAlignment: CrossAxisAlignment.start,
          children: <Widget>[
            if (author.isNotEmpty) Text('作者：$author'),
            if (group.isNotEmpty) Text('分组：$group'),
            if (source.isNotEmpty) Text('来源：$source'),
            if (file.isNotEmpty) Text('文件：$file', maxLines: 2, overflow: TextOverflow.ellipsis),
            Text('阅读进度：${percent.toStringAsFixed(0)}%'),
          ],
        ),
        actions: <Widget>[
          if (ocrOn)
            TextButton(
              onPressed: () => Navigator.of(dialog).pop('ocr'),
              child: const Text('OCR 重排'),
            ),
          TextButton(
            onPressed: () => Navigator.of(dialog).pop(),
            child: const Text('知道了'),
          ),
        ],
      ),
    );
    if (!mounted || action == null) return;
    if (action == 'ocr') await _startOcr(entry);
  }

  void _enterSelection(int id) {
    if (_selectionMode && _selected.contains(id)) return;
    setState(() {
      _selectionMode = true;
      _selected.add(id);
    });
  }

  void _toggleSelected(int id) {
    setState(() {
      if (_selected.contains(id)) {
        _selected.remove(id);
      } else {
        _selected.add(id);
      }
      if (_selected.isEmpty) _selectionMode = false;
    });
  }

  void _exitSelection() {
    if (!mounted) return;
    setState(() {
      _selectionMode = false;
      _selected.clear();
    });
  }

  Future<void> _batchStatus() async {
    final NativeBridge? bridge = _bridge;
    if (bridge == null || _selected.isEmpty) return;
    final String? status = await _pickStatus('');
    if (!mounted || status == null) return;
    final List<int> ids = _selected.toList();
    setState(() => _busy = true);
    final Map<String, dynamic> res = await bridge.call('bookshelf.batch', <String, dynamic>{
      'ids': ids,
      'action': 'update',
      'patch': <String, dynamic>{'status': status},
    });
    if (!mounted) return;
    setState(() => _busy = false);
    if (res['ok'] == true) {
      final int affected = _countOf(res['affected'], fallback: ids.length);
      _exitSelection();
      _showSnack('已把 $affected 本书改为「${_statusLabel(status)}」');
      await _loadGroups();
      await _loadItems();
    } else {
      _showSnack('批量修改失败：${res['error'] ?? '未知错误'}');
    }
  }

  Future<void> _batchDelete() async {
    final NativeBridge? bridge = _bridge;
    if (bridge == null || _selected.isEmpty) return;
    final List<int> ids = _selected.toList();
    final bool confirmed = await _confirm(
      '批量删除',
      '确定从书架删除选中的 ${ids.length} 本书吗？本地文件不会被删除。',
      '删除',
    );
    if (!confirmed || !mounted) return;
    setState(() => _busy = true);
    final Map<String, dynamic> res = await bridge.call('bookshelf.batch', <String, dynamic>{
      'ids': ids,
      'action': 'delete',
    });
    if (!mounted) return;
    setState(() => _busy = false);
    if (res['ok'] == true) {
      final int affected = _countOf(res['affected'], fallback: ids.length);
      _exitSelection();
      _showSnack('已删除 $affected 本书');
      await _loadGroups();
      await _loadItems();
    } else {
      _showSnack('批量删除失败：${res['error'] ?? '未知错误'}');
    }
  }

  // ------------------------------------------------------------ 单本操作

  Future<void> _openBook(Map<String, dynamic> entry) async {
    final NativeBridge? bridge = _bridge;
    if (bridge == null) {
      _showSnack('需要 Rust 引擎');
      return;
    }
    final String sourceId = _textOf(entry['source_id']);
    final String sourceUrl = _textOf(entry['source_url']);
    final String filePath = _textOf(entry['file_path']);
    final String format = _textOf(entry['format']).toLowerCase();
    final bool online = format == 'online' ||
        (filePath.isEmpty && sourceId.isNotEmpty && sourceUrl.isNotEmpty);

    if (online && sourceId.isNotEmpty && sourceUrl.isNotEmpty) {
      final int chapter = _intOf(entry['current_chapter']);
      final int id = _intOf(entry['id']);
      await Navigator.of(context).push(
        MaterialPageRoute<void>(
          builder: (BuildContext context) => ReaderScreen(
            bridge: bridge,
            sourceId: sourceId,
            bookUrl: sourceUrl,
            chapter: chapter,
            title: _textOf(entry['title']),
            author: _textOf(entry['author']),
            bookId: id > 0 ? id : null,
            totalChapters: _intOf(entry['total_chapters']),
          ),
        ),
      );
    } else if (filePath.isNotEmpty) {
      // 本地书：开源阅读（Legado）整包嵌入后走它的原生阅读器；
      // 开关关掉 / 格式不受支持 / 桥接失败时回退自带阅读器。
      final bool opened = await _openLocalWithLegado(entry, format, filePath);
      if (!opened) {
        await Navigator.of(context).push(
          MaterialPageRoute<void>(
            builder: (BuildContext context) => ReaderScreen(
              bridge: bridge,
              book: entry,
            ),
          ),
        );
      }
    } else {
      // v3.11 AC1：没文件没书源 → 给「去搜书 / 去详情页下载」出口，不再只弹一句提示。
      await _showNotDownloadedDialog(entry);
      return;
    }
    if (!mounted) return;
    await _loadItems();
    await _loadLifetime();
  }

  /// 下载队列的匹配键：「书名|作者」（都转小写、去首尾空格）。
  static String _queueKey(String title, String author) =>
      '${title.trim().toLowerCase()}|${author.trim().toLowerCase()}';

  /// 找一本书对应的下载任务：先按「书名 + 作者」，引擎没给作者时按书名兜底。
  QueueJob? _queueJobOf(Map<String, dynamic> entry) {
    final String title = _textOf(entry['title'], fallback: '未命名').trim();
    final String author = _textOf(entry['author']).trim();
    if (author.isNotEmpty) {
      final QueueJob? exact = _queueByKey[_queueKey(title, author)];
      if (exact != null) return exact;
    }
    return _queueNoAuthor[title.toLowerCase()];
  }

  /// v3.11 AC1：没文件没书源的书点开时的出口。
  ///
  /// 正在下载 / 排队 → 只提示「正在下载中（排队第 N 位）」；
  /// 否则弹对话框：去搜书（推荐页填书名搜索）或去详情页下载。
  Future<void> _showNotDownloadedDialog(Map<String, dynamic> entry) async {
    final String title = _textOf(entry['title'], fallback: '未命名');
    // 先读一次最新的队列，判断这本书是否正在下载 / 排队。
    await _loadQueue();
    if (!mounted) return;
    final QueueJob? job = _queueJobOf(entry);
    if (job != null && job.active) {
      if (job.state == 'queued') {
        _showSnack('$title正在下载中（排队第 ${job.position} 位），下载好就能打开');
      } else {
        _showSnack('$title正在下载中，下载好就能打开');
      }
      return;
    }
    final bool? goSearch = await showDialog<bool>(
      context: context,
      builder: (BuildContext dialog) => AlertDialog(
        title: Text('$title还没下载到本地',
            style: const TextStyle(fontSize: 15)),
        content: const Text(
          '它加入了书架，但当时没下载（可能是当日下载额度用完了）。'
          '可以去详情页重新下载，或者搜一下这本书。',
          style: TextStyle(fontSize: 13, height: 1.6),
        ),
        actions: <Widget>[
          TextButton(
            onPressed: () => Navigator.of(dialog).pop(true),
            child: const Text('去搜书'),
          ),
          TextButton(
            onPressed: () => Navigator.of(dialog).pop(false),
            child: const Text('去详情页下载'),
          ),
        ],
      ),
    );
    if (!mounted) return;
    if (goSearch == true) {
      widget.onFindBook?.call(title);
    } else if (goSearch == false) {
      await Navigator.of(context).push(
        MaterialPageRoute<void>(
          builder: (BuildContext context) => BookDetailScreen(
            item: feedItemFromJson(entry),
            bridge: _bridge,
          ),
        ),
      );
      // 从详情页回来：书架条目可能已可打开，重新读一遍。
      if (mounted) await _loadAll();
    }
  }

  /// 本地书是否走开源阅读：开关开 + 格式受支持。
  Future<bool> _shouldUseLegado(String format, String filePath) async {
    final bool enabled = await legadoEmbedEnabled();
    return LegadoRoute(
      online: false,
      format: format,
      filePath: filePath,
      embedEnabled: enabled,
    ).useLegado;
  }

  /// 用开源阅读打开本地书；返回 false 表示没打开成（调用方回退自带阅读器）。
  ///
  /// 文件先拷进 App 私有目录再传绝对路径：开源阅读的 `inputStream()` 对非 content://
  /// 走 `FileInputStream`，App 私有目录不需要任何存储权限。
  Future<bool> _openLocalWithLegado(
    Map<String, dynamic> entry,
    String format,
    String filePath,
  ) async {
    if (!await _shouldUseLegado(format, filePath)) return false;
    try {
      final File source = File(filePath);
      if (!source.existsSync()) {
        if (mounted) _showSnack('本地文件不存在，改用自带阅读器：$filePath');
        return false;
      }
      final String fileName = source.path.split(Platform.pathSeparator).last;
      final Directory local = await getApplicationDocumentsDirectory();
      final Directory shelfDir = Directory('${local.path}${Platform.pathSeparator}legado');
      await shelfDir.create(recursive: true);
      final File target = File(
        '${shelfDir.path}${Platform.pathSeparator}$fileName',
      );
      if (!target.existsSync() || target.lengthSync() != source.lengthSync()) {
        await source.copy(target.path);
      }
      final LegadoBridge legado = LegadoBridge();
      // 先挂上「等它回来」：开源阅读读完、按返回后 App 回到前台才同步进度（AC6）。
      final Completer<void> returned = Completer<void>();
      _legadoReturn = returned;
      // v3.12 AC1 / v3.13：把适用于这本书的替换规则、App 的阅读设置一起带过去。
      final List<Map<String, dynamic>> replaceRules =
          await _replaceRulesFor(filePath, _textOf(entry['title']));
      // v3.13 AC3：PDF 在开源阅读里是逐页图片，页面文字没有东西可替换，先讲清楚（每次启动第一次打开 PDF 时提示）。
      if (format == 'pdf' && replaceRules.isNotEmpty && !_pdfReplaceHintShown && mounted) {
        _pdfReplaceHintShown = true;
        await _showLegadoNotice('PDF 页面是图片，文字替换只作用于听书/搜索文本，页面文字不会变。');
      }
      await _warnIfManualReplaceMode();
      final String? error = await legado.openBook(
        path: target.path,
        fileName: fileName,
        title: _textOf(entry['title']),
        author: _textOf(entry['author']),
        progressPercent: _doubleOf(entry['progress']),
        replaceRules: replaceRules,
        readerConfig: await _legadoReaderConfig(),
      );
      if (error != null) {
        _legadoReturn = null;
        _showSnack('开源阅读打不开这本书：$error');
        return false;
      }
      await _captureLegadoStyleSnapshot();
      // 等开源阅读的阅读界面退出（App 回到前台），再把它那一行的进度写回我们书架。
      // 超时只是兜底：正常路径一定会等到 resumed 事件。
      await returned.future.timeout(const Duration(hours: 3), onTimeout: () {});
      _legadoReturn = null;
      await _syncLegadoProgress(entry, target.path);
      // v3.14：把用户在开源阅读里改过的阅读样式同步回 App。
      await _syncLegadoStyle();
      // v3.13 AC8：开源阅读里读的时长并进阅读生涯（累计 / 今日 / 连续天数），并刷新顶部卡片。
      await _syncLegadoReadTime(entry, target.path);
      // v3.13 AC10：第一次读完回到书架时提示一次「书内搜索在哪」（在阅读页里弹会被阅读页盖住）。
      await _maybeShowSearchHint();
      return true;
    } catch (e) {
      _legadoReturn = null;
      debugPrint('开源阅读打开失败：$e');
      if (mounted) _showSnack('开源阅读打开失败，已改用自带阅读器：$e');
      return false;
    }
  }

  /// 读开源阅读那一行的阅读进度，换算成 0~1 写进 `progress`。
  Future<void> _syncLegadoProgress(
    Map<String, dynamic> entry,
    String bookUrl,
  ) async {
    final NativeBridge? bridge = _bridge;
    if (bridge == null) return;
    try {
      final Map<String, Object>? progress = await LegadoBridge().getProgress(bookUrl);
      if (progress == null) return;
      final double? percent = legadoProgressPercent(progress);
      if (percent == null) return;
      // `bookshelf.update` 不收进度字段（BookshelfPatch 没有 progress），
      // 进度走 `bookshelf.progress`（save_progress：写 reading_progress 行并同步书架 progress）。
      await bridge.call('bookshelf.progress', <String, dynamic>{
        'book_id': _intOf(entry['id']),
        'percent': percent,
        'chapter_index': _intOf(progress['durChapterIndex']),
        'chapter_title': _textOf(progress['durChapterTitle']),
      });
    } catch (_) {}
  }

  /// 扫描版 PDF 的「OCR 重排」（AC5）：逐页识别 → 拼 TXT → 交给开源阅读读。
  ///
  /// 弹一个不可关闭的进度对话框；完成后用 [LegadoBridge.openBook] 打开识别出的
  /// TXT（开源阅读按 TXT 解析并重排），返回后用 txt 路径同步进度。
  Future<void> _startOcr(Map<String, dynamic> entry) async {
    final String filePath = _textOf(entry['file_path']);
    if (filePath.isEmpty || !filePath.toLowerCase().endsWith('.pdf')) {
      _showSnack('OCR 重排只支持本地 PDF 文件');
      return;
    }
    final OcrService service = OcrService();
    bool cancelled = false;
    final ValueNotifier<String> progressText = ValueNotifier<String>('正在准备识别…');
    final ValueNotifier<double> progressValue = ValueNotifier<double>(0);

    // 先挂进度对话框（不可关闭），识别在后台跑。
    showDialog<void>(
      context: context,
      barrierDismissible: false,
      builder: (BuildContext ctx) => AlertDialog(
        title: const Text('OCR 重排'),
        content: Column(
          mainAxisSize: MainAxisSize.min,
          crossAxisAlignment: CrossAxisAlignment.start,
          children: <Widget>[
            ValueListenableBuilder<String>(
              valueListenable: progressText,
              builder: (BuildContext _, String text, Widget? __) =>
                  Text(text, style: const TextStyle(fontSize: 13)),
            ),
            const SizedBox(height: 12),
            ValueListenableBuilder<double>(
              valueListenable: progressValue,
              builder: (BuildContext _, double value, Widget? __) =>
                  LinearProgressIndicator(
                value: value <= 0 ? null : value,
                minHeight: 6,
              ),
            ),
          ],
        ),
        actions: <Widget>[
          TextButton(
            onPressed: () => cancelled = true,
            child: const Text('取消'),
          ),
        ],
      ),
    );

    String? txtPath;
    String? error;
    try {
      txtPath = await service.reflow(
        pdfPath: filePath,
        onProgress: (int done, int total) {
          progressText.value = '正在识别第 $done/$total 页…';
          progressValue.value = total <= 0 ? 0 : done / total;
        },
        isCancelled: () => cancelled,
      );
    } on OcrCancelled {
      error = '已取消识别，已识别的页会保留，下次接着识别';
    } on OcrException catch (e) {
      error = e.message;
    } catch (e) {
      error = 'OCR 重排失败：$e';
    } finally {
      progressText.dispose();
      progressValue.dispose();
    }
    if (!mounted) return;
    // 关掉进度对话框。
    Navigator.of(context, rootNavigator: true).pop();
    if (error != null) {
      _showSnack(error);
      return;
    }
    final bool opened = await _openOcrWithLegado(entry, txtPath!);
    if (!opened && mounted) {
      // 关掉了「本地书用开源阅读阅读」：OCR 结果用自带阅读器打开（文件已是 TXT）。
      final Map<String, dynamic> entryForReader = <String, dynamic>{
        ...entry,
        'file_path': txtPath,
        'format': 'txt',
      };
      final NativeBridge? bridge = _bridge;
      if (bridge != null) {
        await Navigator.of(context).push(
          MaterialPageRoute<void>(
            builder: (BuildContext context) => ReaderScreen(bridge: bridge, book: entryForReader),
          ),
        );
      }
    }
    await _loadItems();
    await _loadLifetime();
  }

  /// 用开源阅读打开 OCR 识别出的 TXT（它就是「重排」后的书），
  /// 返回后用 txt 路径读进度 / 时长写回书架。
  ///
  /// v3.13 AC1：补传替换规则（之前漏传会导致开源阅读把 `group=每日书单` 的规则全部删光），
  /// 并且尊重「本地书用开源阅读阅读」开关——关掉时返回 false，由调用方回退自带阅读器。
  Future<bool> _openOcrWithLegado(
    Map<String, dynamic> entry,
    String txtPath,
  ) async {
    if (!await _shouldUseLegado('txt', txtPath)) return false;
    try {
      final File txt = File(txtPath);
      if (!txt.existsSync()) {
        _showSnack('OCR 结果文件不存在：$txtPath');
        return false;
      }
      final String originalName = _textOf(entry['file_path'])
          .split(Platform.pathSeparator)
          .last;
      final LegadoBridge legado = LegadoBridge();
      // 先挂上「等它回来」：读完、按返回、App 回到前台才同步进度。
      final Completer<void> returned = Completer<void>();
      _legadoReturn = returned;
      await _warnIfManualReplaceMode();
      final String? error = await legado.openBook(
        path: txtPath,
        // 后缀决定开源阅读的解析器：`<原名>.txt` 的最后一个后缀是 .txt → TXT 解析。
        fileName: '$originalName.txt',
        title: _textOf(entry['title']),
        author: _textOf(entry['author']),
        replaceRules: await _replaceRulesFor(txtPath, _textOf(entry['title'])),
        readerConfig: await _legadoReaderConfig(),
      );
      if (error != null) {
        _legadoReturn = null;
        _showSnack('开源阅读打不开识别结果：$error');
        return false;
      }
      await _captureLegadoStyleSnapshot();
      await returned.future.timeout(const Duration(hours: 3), onTimeout: () {});
      _legadoReturn = null;
      // 注意：bookUrl 必须是 txt 路径（不是 pdf 路径）。
      await _syncLegadoProgress(entry, txtPath);
      await _syncLegadoStyle();
      await _syncLegadoReadTime(entry, txtPath);
      await _maybeShowSearchHint();
      return true;
    } catch (e) {
      _legadoReturn = null;
      debugPrint('OCR 重排后打开失败：$e');
      if (mounted) _showSnack('OCR 重排后打开失败：$e');
      return false;
    }
  }

  /// 算「适用于这本书」的替换规则（v3.13：主入口和 OCR 入口共用一份口径）。
  Future<List<Map<String, dynamic>>> _replaceRulesFor(
    String filePath,
    String title,
  ) async {
    final List<ReplaceRule> rulesForThisBook = ReplaceRuleStore.load(
      await SharedPreferences.getInstance(),
    ).rulesForBook(bookKey: filePath, title: title);
    return <Map<String, dynamic>>[
      for (final ReplaceRule rule in rulesForThisBook)
        <String, dynamic>{
          'name': rule.name,
          'pattern': rule.pattern,
          'replacement': rule.replacement,
          'isRegex': rule.isRegex,
          'scopeTitle': rule.scopeTitle,
          'scopeContent': rule.scopeContent,
          'enabled': rule.enabled,
          'order': rule.order,
        },
    ];
  }

  /// v3.14：只把「用户在 App 里明确改过、且最后一次不是在开源阅读里改的」项同步给开源阅读。
  ///
  /// 以前每次打开书都把 App 的全部默认值（字号 18 / 行距 1.8 / 翻页覆盖…）灌进开源阅读，
  /// 用户在开源阅读里调好的样式被冲掉。现在：
  /// - 没改过的项不传 → 开源阅读保持原样；
  /// - 用户最后一次在开源阅读里改的项（by = legado）不传 → 不会被 App 的旧值盖回去；
  /// - 用户改过（by = app / file / migration）的项才传。
  Future<Map<String, dynamic>> _legadoReaderConfig() async {
    try {
      final ConfigStore? store = ConfigStore.instance;
      if (store == null) return const <String, dynamic>{};
      bool push(String key) {
        if (!store.isUserSet(key)) return false;
        return store.userSetBy(key) != 'legado';
      }

      final SharedPreferences prefs = await SharedPreferences.getInstance();
      final ReaderConfig cfg = ReaderConfig.fromPrefs(prefs);
      final ReaderPalette palette = readerPaletteById(cfg.paletteId);
      final Map<String, dynamic> config = <String, dynamic>{};

      if (push(ReaderPrefsKeys.kFontSize)) {
        config['textSize'] = cfg.fontSize;
      }
      if (push(ReaderPrefsKeys.kLineHeight)) {
        config['lineHeight'] = cfg.lineHeight;
      }
      if (push(ReaderPrefsKeys.kPageTurn)) {
        config['pageTurn'] = cfg.pageTurn.id;
      }
      final bool pushCustomFg = push(ReaderPrefsKeys.kCustomFg) && cfg.customFg.isNotEmpty;
      final bool pushCustomBg = push(ReaderPrefsKeys.kCustomBg) && cfg.customBg.isNotEmpty;
      final bool pushPalette = push(ReaderPrefsKeys.kPaletteId) && !cfg.followSystem;
      if (pushCustomFg) {
        config['textColor'] = cfg.customFg;
      } else if (pushPalette) {
        config['textColor'] = palette.hexForeground;
      }
      if (pushCustomBg) {
        config['backgroundColor'] = cfg.customBg;
      } else if (pushPalette) {
        config['backgroundColor'] = palette.hexBackground;
      }
      if (push(ReaderPrefsKeys.kFontId)) {
        if (cfg.fontId.startsWith('custom:')) {
          final String p = customFontPath(cfg.fontId);
          if (p.isNotEmpty) {
            config['fontPath'] = p;
          } else {
            config['fontFamily'] = 'sans';
          }
        } else {
          // 系统字体族：serif → 开源阅读 systemTypefaces=1，其它都按无衬线（0）。
          config['fontFamily'] = cfg.fontId == 'serif' ? 'serif' : 'sans';
        }
      }
      if (push('engine.tts_rate')) {
        final Object? rate = store.valueOf('engine.tts_rate');
        if (rate is num) {
          final double f = rate.toDouble();
          final double mult = f > 2.0 ? f / 180.0 : f;
          config['ttsRate'] = mult.clamp(0.5, 2.0).toDouble();
        }
      }
      if (push('engine.tts_engine')) {
        final String engine = _textOf(store.valueOf('engine.tts_engine'));
        if (engine.isNotEmpty) config['ttsEngine'] = engine;
      }
      return config;
    } catch (_) {
      return const <String, dynamic>{};
    }
  }

  /// 打开书后立刻记一份开源阅读当前样式快照（此刻等于刚同步过去的状态），
  /// 回来时再读一次对比，就能知道用户在开源阅读里改了什么。
  Future<void> _captureLegadoStyleSnapshot() async {
    try {
      final Map<String, Object>? style = await const LegadoBridge().getReaderStyle();
      if (style != null) {
        await ConfigStore.instance?.setLegadoSnapshot('reader_style', style, by: 'app');
      }
    } catch (_) {}
  }

  /// 从开源阅读回来：对比样式快照，用户在开源阅读里改过的项同步回 App（最后一次改的那边为准）。
  Future<void> _syncLegadoStyle() async {
    try {
      final ConfigStore? store = ConfigStore.instance;
      if (store == null) return;
      final Map<String, Object>? cur = await const LegadoBridge().getReaderStyle();
      if (cur == null) return;
      final Object? snapRaw = store.legadoSnapshot('reader_style');
      final Map<String, dynamic> snapshot = snapRaw is Map
          ? Map<String, dynamic>.from(snapRaw)
          : <String, dynamic>{};
      bool changed(String key) => snapshot.isEmpty || snapshot[key] != cur[key];

      final SharedPreferences prefs = await SharedPreferences.getInstance();
      final Map<String, dynamic> prefPatch = <String, dynamic>{};
      final Map<String, dynamic> enginePatch = <String, dynamic>{};

      if (changed('textSize')) {
        final Object? v = cur['textSize'];
        if (v is num && v >= 10 && v <= 48) {
          prefPatch[ReaderPrefsKeys.kFontSize] = v.toDouble().clamp(12.0, 32.0).toDouble();
        }
      }
      if (changed('lineSpacingExtra')) {
        final Object? extra = cur['lineSpacingExtra'];
        final Object? size = cur['textSize'];
        if (extra is num && size is num) {
          final double lh = 1.0 + extra.toDouble() / (size.toDouble() < 12 ? 12 : size.toDouble());
          prefPatch[ReaderPrefsKeys.kLineHeight] =
              (lh.clamp(1.2, 3.0) * 20).round() / 20;
        }
      }
      if (changed('pageAnim')) {
        const Map<int, String> animToId = <int, String>{
          0: 'cover',
          1: 'swipe',
          2: 'simulation',
          3: 'scroll',
          4: 'none',
          5: 'fade',
        };
        final String? id = animToId[(cur['pageAnim'] as num?)?.toInt()];
        if (id != null) prefPatch[ReaderPrefsKeys.kPageTurn] = id;
      }
      if (changed('textColor')) {
        final String hex = _textOf(cur['textColor']);
        if (RegExp(r'^#[0-9a-fA-F]{6}$').hasMatch(hex)) {
          prefPatch[ReaderPrefsKeys.kCustomFg] = hex;
        }
      }
      if (changed('bgStr') || changed('bgType')) {
        final String hex = _textOf(cur['bgStr']);
        if ((cur['bgType'] as num?)?.toInt() == 0 &&
            RegExp(r'^#[0-9a-fA-F]{6}$').hasMatch(hex)) {
          prefPatch[ReaderPrefsKeys.kCustomBg] = hex;
        }
      }
      if (changed('textFont') || changed('systemTypefaces')) {
        final String path = _textOf(cur['textFont']);
        if (path.isEmpty) {
          final int sys = (cur['systemTypefaces'] as num?)?.toInt() ?? 1;
          prefPatch[ReaderPrefsKeys.kFontId] = sys == 1 ? 'serif' : 'sans';
        } else {
          // 开源阅读选的是字体文件：如果 App 里已导入同名（同路径）字体就对应过去。
          String? matched;
          for (final ReaderFont f in readerFontList()) {
            if (!f.id.startsWith('custom:')) continue;
            if (customFontPath(f.id) == path) {
              matched = f.id;
              break;
            }
          }
          if (matched == null) {
            final String base = path.split(Platform.pathSeparator).last;
            final int dot = base.lastIndexOf('.');
            final String family = (dot > 0 ? base.substring(0, dot) : base).trim();
            if (family.isNotEmpty && customFontPaths.containsKey('custom:$family')) {
              matched = 'custom:$family';
            }
          }
          if (matched != null) prefPatch[ReaderPrefsKeys.kFontId] = matched;
        }
      }
      if (changed('ttsSpeechRate')) {
        final Object? sr = cur['ttsSpeechRate'];
        if (sr is num) {
          final double mult = ((sr.toDouble() + 5) / 10).clamp(0.5, 2.0).toDouble();
          enginePatch['tts_rate'] = mult;
        }
      }

      if (prefPatch.isNotEmpty) {
        final Map<String, String> kinds = <String, String>{
          ReaderPrefsKeys.kFontSize: 'double',
          ReaderPrefsKeys.kLineHeight: 'double',
          ReaderPrefsKeys.kPageTurn: 'string',
          ReaderPrefsKeys.kCustomFg: 'string',
          ReaderPrefsKeys.kCustomBg: 'string',
          ReaderPrefsKeys.kFontId: 'string',
        };
        for (final MapEntry<String, dynamic> e in prefPatch.entries) {
          if (kinds[e.key] == 'double') {
            await prefs.setDouble(e.key, (e.value as num).toDouble());
          } else {
            await prefs.setString(e.key, '${e.value}');
          }
        }
      }
      if (enginePatch.isNotEmpty) {
        final NativeBridge? bridge = _bridge;
        if (bridge != null && bridge.available) {
          await bridge.call('settings.update', enginePatch);
        }
      }
      await store.setLegadoSnapshot('reader_style', cur, by: 'legado');
      if (prefPatch.isNotEmpty || enginePatch.isNotEmpty) {
        // 记成「最后一次是开源阅读改的」，下次打开不再用 App 的旧值盖回去。
        await store.persist(by: 'legado');
      }
    } catch (_) {}
  }

  /// v3.13 AC3：每次启动第一次打开带规则的 PDF 时讲解一次（阅读页会盖住书架上的提示，所以用对话框）。
  bool _pdfReplaceHintShown = false;

  /// v3.13 AC5：开源阅读开了「手动净化规则」时会盖掉 App 的替换设置 → 弹一次提醒（不改用户设置）。
  bool _manualReplaceHintShown = false;

  Future<void> _showLegadoNotice(String message) async {
    if (!mounted) return;
    await showDialog<void>(
      context: context,
      builder: (BuildContext ctx) => AlertDialog(
        title: const Text('提示'),
        content: Text(message),
        actions: <Widget>[
          TextButton(
            onPressed: () => Navigator.of(ctx).pop(),
            child: const Text('知道了'),
          ),
        ],
      ),
    );
  }

  /// v3.14：开源阅读开着「手动净化规则」时会盖掉 App 的替换设置。
  /// 以前只让用户自己去开源阅读里关；现在弹窗里可以直接「关闭并继续」。
  Future<void> _warnIfManualReplaceMode() async {
    if (_manualReplaceHintShown) return;
    try {
      final LegadoBridge legado = LegadoBridge();
      final bool manual = await legado.getReplaceMode();
      if (!manual || !mounted) return;
      _manualReplaceHintShown = true;
      final bool? disable = await showDialog<bool>(
        context: context,
        builder: (BuildContext ctx) => AlertDialog(
          title: const Text('提示'),
          content: const Text(
            '开源阅读里开着「手动净化规则」，它会盖掉 App 的替换设置。是否关闭它并继续打开这本书？',
          ),
          actions: <Widget>[
            TextButton(
              onPressed: () => Navigator.of(ctx).pop(false),
              child: const Text('知道了'),
            ),
            FilledButton(
              onPressed: () => Navigator.of(ctx).pop(true),
              child: const Text('关闭并继续'),
            ),
          ],
        ),
      );
      if (disable == true) {
        await legado.setReplaceMode(false);
      }
    } catch (_) {}
  }

  /// v3.13 AC10：第一次用开源阅读打开本地书时，提示一次书内搜索在哪。
  Future<void> _maybeShowSearchHint() async {
    try {
      final SharedPreferences prefs = await SharedPreferences.getInstance();
      if (prefs.getBool(_searchHintKey) == true) return;
      await prefs.setBool(_searchHintKey, true);
      if (mounted) {
        _showSnack('书内搜索在阅读页底部放大镜；长按正文选字也有「全文搜索」');
      }
    } catch (_) {}
  }

  static const String _searchHintKey = 'reader_search_hint_shown';

  /// v3.13 AC8：把开源阅读里这本书的累计阅读时长并进阅读生涯（`legado.sync_read_time`）。
  Future<void> _syncLegadoReadTime(
    Map<String, dynamic> entry,
    String bookUrl,
  ) async {
    final NativeBridge? bridge = _bridge;
    if (bridge == null) return;
    try {
      final Map<String, Object>? t = await LegadoBridge().getReadTime(bookUrl);
      if (t == null) return;
      final Object? rawMs = t['readTimeMs'];
      final int ms = rawMs is num ? rawMs.toInt() : 0;
      if (ms <= 0) return;
      final String name = _textOf(t['bookName']);
      final String author = _textOf(t['author']);
      final Object? rawLast = t['lastRead'];
      final int last = rawLast is num ? rawLast.toInt() : 0;
      final Map<String, dynamic> res = await bridge.call('legado.sync_read_time', <String, dynamic>{
        'book_key': '$name\u0000$author',
        'read_time_ms': ms,
        'last_read_ms': last,
        'book_id': _intOf(entry['id']),
      });
      if (res['ok'] == true && mounted) await _loadLifetime();
    } catch (_) {}
  }

  Future<void> _toggleStar(Map<String, dynamic> entry) async {
    final NativeBridge? bridge = _bridge;
    if (bridge == null) {
      _showSnack('需要 Rust 引擎');
      return;
    }
    final int id = _intOf(entry['id']);
    final bool starred = _boolOf(entry['starred']);
    final Map<String, dynamic> res = await bridge.call('bookshelf.update', <String, dynamic>{
      'id': id,
      'starred': !starred,
    });
    if (!mounted) return;
    if (res['ok'] == true) {
      setState(() => entry['starred'] = !starred);
    } else {
      _showSnack('操作失败：${res['error'] ?? '未知错误'}');
    }
  }

  Future<void> _editGroup(Map<String, dynamic> entry) async {
    final NativeBridge? bridge = _bridge;
    if (bridge == null) {
      _showSnack('需要 Rust 引擎');
      return;
    }
    final String current = _textOf(entry['group_name'], fallback: '默认');
    final List<String> known = _knownGroups();
    final TextEditingController controller = TextEditingController(text: current);
    final String? group = await showDialog<String>(
      context: context,
      builder: (BuildContext dialogContext) {
        return AlertDialog(
          title: const Text('移动到分组'),
          content: SingleChildScrollView(
            child: Column(
              mainAxisSize: MainAxisSize.min,
              crossAxisAlignment: CrossAxisAlignment.start,
              children: <Widget>[
                TextField(
                  controller: controller,
                  autofocus: true,
                  decoration: const InputDecoration(
                    hintText: '分组名称',
                    border: OutlineInputBorder(),
                    isDense: true,
                  ),
                ),
                if (known.isNotEmpty) ...<Widget>[
                  const SizedBox(height: 10),
                  Wrap(
                    spacing: 6,
                    runSpacing: 6,
                    children: known
                        .map(
                          (String name) => ActionChip(
                            label: Text(name, style: const TextStyle(fontSize: 12)),
                            onPressed: () => Navigator.of(dialogContext).pop(name),
                          ),
                        )
                        .toList(),
                  ),
                ],
              ],
            ),
          ),
          actions: <Widget>[
            TextButton(
              onPressed: () => Navigator.of(dialogContext).pop(),
              child: const Text('取消'),
            ),
            TextButton(
              onPressed: () => Navigator.of(dialogContext).pop(controller.text.trim()),
              child: const Text('保存'),
            ),
          ],
        );
      },
    );
    controller.dispose();
    if (!mounted || group == null) return;
    final String target = group.trim();
    if (target.isEmpty || target == current) return;
    final int id = _intOf(entry['id']);
    final Map<String, dynamic> res = await bridge.call('bookshelf.update', <String, dynamic>{
      'id': id,
      'group_name': target,
    });
    if (!mounted) return;
    if (res['ok'] == true) {
      _showSnack('已移动到「$target」');
      await _loadGroups();
      await _loadItems();
    } else {
      _showSnack('修改失败：${res['error'] ?? '未知错误'}');
    }
  }

  Future<void> _editStatus(Map<String, dynamic> entry) async {
    final NativeBridge? bridge = _bridge;
    if (bridge == null) {
      _showSnack('需要 Rust 引擎');
      return;
    }
    final String current = _textOf(entry['status'], fallback: 'want');
    final String? status = await _pickStatus(current);
    if (!mounted || status == null || status == current) return;
    final int id = _intOf(entry['id']);
    final Map<String, dynamic> res = await bridge.call('bookshelf.update', <String, dynamic>{
      'id': id,
      'status': status,
    });
    if (!mounted) return;
    if (res['ok'] == true) {
      _showSnack('已改为「${_statusLabel(status)}」');
      await _loadGroups();
      await _loadItems();
    } else {
      _showSnack('修改失败：${res['error'] ?? '未知错误'}');
    }
  }

  Future<void> _deleteEntry(Map<String, dynamic> entry) async {
    final NativeBridge? bridge = _bridge;
    if (bridge == null) {
      _showSnack('需要 Rust 引擎');
      return;
    }
    final String title = _textOf(entry['title'], fallback: '未命名');
    final bool confirmed = await _confirm(
      '删除书籍',
      '确定从书架删除「$title」吗？本地文件不会被删除。',
      '删除',
    );
    if (!confirmed || !mounted) return;
    final int id = _intOf(entry['id']);
    final Map<String, dynamic> res = await bridge.call('bookshelf.remove', <String, dynamic>{'id': id});
    if (!mounted) return;
    if (res['ok'] == true) {
      _showSnack('已删除「$title」');
      await _loadGroups();
      await _loadItems();
    } else {
      _showSnack('删除失败：${res['error'] ?? '未知错误'}');
    }
  }

  Future<void> _importLocal() async {
    final NativeBridge? bridge = _bridge;
    if (bridge == null) {
      _showSnack('需要 Rust 引擎');
      return;
    }
    try {
      const XTypeGroup group = XTypeGroup(
        label: '电子书',
        extensions: <String>['txt', 'epub', 'pdf', 'mobi', 'azw3', 'azw', 'prc'],
      );
      final XFile? file = await openFile(acceptedTypeGroups: <XTypeGroup>[group]);
      if (file == null || !mounted) return;
      final String path = await _resolveImportPath(file);
      if (!mounted) return;
      setState(() => _busy = true);
      final Map<String, dynamic> res = await bridge.call(
        'bookshelf.import_local',
        <String, dynamic>{'path': path},
      );
      if (!mounted) return;
      setState(() => _busy = false);
      if (res['ok'] == true) {
        final Object? item = res['item'];
        String title = file.name;
        if (item is Map) {
          final String itemTitle = _textOf(item['title']);
          if (itemTitle.isNotEmpty) title = itemTitle;
        }
        _showSnack('已导入：$title');
        await _loadAll();
      } else {
        _showSnack('导入失败：${res['error'] ?? '未知错误'}');
      }
    } catch (error) {
      if (!mounted) return;
      setState(() => _busy = false);
      _showSnack('导入失败：$error');
    }
  }

  /// Android 上 `file_selector` 可能返回 `content://` 地址；Rust 只认文件系统路径，
  /// 拿不到真实路径时把内容复制到 App 临时目录再交给 Rust。
  Future<String> _resolveImportPath(XFile file) async {
    final String raw = file.path;
    try {
      if (raw.isNotEmpty && !raw.startsWith('content://') && await File(raw).exists()) {
        return raw;
      }
    } catch (_) {
      // 继续尝试复制到临时目录。
    }
    try {
      final Directory tempDir = await getTemporaryDirectory();
      final String name = file.name.replaceAll('/', '_').replaceAll('\\', '_');
      final String safeName = name.isEmpty ? 'import_book' : name;
      final File copy = File(
        '${tempDir.path}/import_${DateTime.now().millisecondsSinceEpoch}_$safeName',
      );
      await copy.writeAsBytes(await file.readAsBytes(), flush: true);
      return copy.path;
    } catch (_) {
      return raw;
    }
  }

  // ------------------------------------------------------------ 对话框

  Future<String?> _pickStatus(String current) {
    return showDialog<String>(
      context: context,
      builder: (BuildContext dialogContext) {
        return SimpleDialog(
          title: const Text('选择状态'),
          children: _statusLabels.entries.map((MapEntry<String, String> item) {
            final bool selected = item.key == current;
            return SimpleDialogOption(
              onPressed: () => Navigator.of(dialogContext).pop(item.key),
              child: Row(
                children: <Widget>[
                  Icon(
                    selected ? Icons.radio_button_checked : Icons.radio_button_off,
                    size: 18,
                    color: selected ? kPrimary : kMuted,
                  ),
                  const SizedBox(width: 8),
                  Text(item.value, style: TextStyle(fontSize: 14, color: kInk)),
                ],
              ),
            );
          }).toList(),
        );
      },
    );
  }

  Future<bool> _confirm(String title, String message, String actionLabel) async {
    final bool? result = await showDialog<bool>(
      context: context,
      builder: (BuildContext dialogContext) => AlertDialog(
        title: Text(title),
        content: Text(message),
        actions: <Widget>[
          TextButton(
            onPressed: () => Navigator.of(dialogContext).pop(false),
            child: const Text('取消'),
          ),
          TextButton(
            onPressed: () => Navigator.of(dialogContext).pop(true),
            child: Text(actionLabel),
          ),
        ],
      ),
    );
    return result == true;
  }

  // ------------------------------------------------------------ 界面

  @override
  Widget build(BuildContext context) {
    return Scaffold(
      appBar: AppBar(
        title: Text(_selectionMode ? '已选 ${_selected.length} 项' : '书架'),
        actions: <Widget>[
          if (_selectionMode)
            TextButton(onPressed: _exitSelection, child: const Text('取消'))
          else ...<Widget>[
            Builder(builder: (BuildContext context) {
              final AppPrefs? prefs = AppPrefsScope.maybeOf(context);
              final bool ibooks = prefs?.shelfView != 'list';
              return IconButton(
                onPressed: prefs == null
                    ? null
                    : () => prefs.setShelfView(ibooks ? 'list' : 'ibooks'),
                tooltip: ibooks ? '切换列表视图' : '切换仿真书架',
                icon: Icon(ibooks ? Icons.view_list_outlined : Icons.view_module_outlined),
              );
            }),
            IconButton(
              onPressed: _bridge == null || _busy ? null : _importLocal,
              tooltip: '导入本地文件',
              icon: const Icon(Icons.file_upload_outlined),
            ),
            IconButton(
              onPressed: _bridge == null ? null : _refresh,
              tooltip: '刷新',
              icon: const Icon(Icons.refresh),
            ),
          ],
        ],
      ),
      body: _bridge == null ? _buildUnavailable() : _buildBody(),
    );
  }

  Widget _buildUnavailable() {
    final String detail = (widget.bridge != null && widget.bridge!.lastError.isNotEmpty)
        ? widget.bridge!.lastError
        : '未加载 libdailybooks.so，书架与阅读进度暂不可用。旧书单和线上书库仍可正常使用。';
    return Center(
      child: Padding(
        padding: const EdgeInsets.all(24),
        child: Column(
          mainAxisSize: MainAxisSize.min,
          children: <Widget>[
            Icon(Icons.bookmarks_outlined, size: 40, color: kMuted),
            const SizedBox(height: 12),
            Text(
              '需要 Rust 引擎',
              style: TextStyle(fontSize: 16, fontWeight: FontWeight.w600, color: kInk),
            ),
            const SizedBox(height: 6),
            Text(
              detail,
              textAlign: TextAlign.center,
              style: TextStyle(fontSize: 12, color: kMuted, height: 1.5),
            ),
            const SizedBox(height: 14),
            OutlinedButton.icon(
              onPressed: _retryBridge,
              icon: const Icon(Icons.refresh, size: 18),
              label: const Text('重试连接'),
            ),
          ],
        ),
      ),
    );
  }

  Widget _buildBody() {
    return Column(
      children: <Widget>[
        if (!_lifetime.isEmpty) _buildLifetimeCard(),
        Padding(
          padding: const EdgeInsets.fromLTRB(12, 8, 12, 0),
          child: TextField(
            controller: _searchController,
            textInputAction: TextInputAction.search,
            onSubmitted: (_) => _submitSearch(),
            decoration: InputDecoration(
              hintText: '搜索书名 / 作者',
              prefixIcon: Icon(Icons.search, size: 20, color: kMuted),
              suffixIcon: _query.isEmpty
                  ? null
                  : IconButton(
                      tooltip: '清除',
                      icon: Icon(Icons.close, size: 18, color: kMuted),
                      onPressed: _clearSearch,
                    ),
              isDense: true,
              filled: true,
              fillColor: kCard,
              contentPadding: const EdgeInsets.symmetric(horizontal: 12, vertical: 10),
              hintStyle: TextStyle(fontSize: 13, color: kMuted),
              border: OutlineInputBorder(
                borderRadius: BorderRadius.circular(12),
                borderSide: BorderSide(color: kLine),
              ),
              enabledBorder: OutlineInputBorder(
                borderRadius: BorderRadius.circular(12),
                borderSide: BorderSide(color: kLine),
              ),
              focusedBorder: OutlineInputBorder(
                borderRadius: BorderRadius.circular(12),
                borderSide: const BorderSide(color: kPrimary),
              ),
            ),
          ),
        ),
        const SizedBox(height: 8),
        Padding(
          padding: const EdgeInsets.symmetric(horizontal: 12),
          child: SizedBox(
            height: 42,
            child: ListView(
              scrollDirection: Axis.horizontal,
              children: <Widget>[
                TagChip(
                  label: '全部',
                  count: _allCount,
                  selected: _group.isEmpty,
                  onTap: () => _selectGroup(''),
                ),
                ..._allGroupNames().map(
                  (String name) => TagChip(
                    label: name,
                    count: _groupCount(name),
                    selected: _group == name,
                    onTap: () => _selectGroup(name),
                  ),
                ),
              ],
            ),
          ),
        ),
        Padding(
          padding: const EdgeInsets.fromLTRB(12, 6, 12, 4),
          child: Row(
            children: <Widget>[
              Expanded(child: _buildStatusDropdown()),
              const SizedBox(width: 8),
              Expanded(child: _buildSortDropdown()),
            ],
          ),
        ),
        if (_busy) const LinearProgressIndicator(color: kPrimary, minHeight: 2),
        if (_selectionMode)
          Padding(
            padding: const EdgeInsets.fromLTRB(12, 2, 12, 2),
            child: Row(
              children: <Widget>[
                Text(
                  '已选 ${_selected.length} 项',
                  style: TextStyle(fontSize: 12, color: kMuted),
                ),
                const Spacer(),
                TextButton(
                  onPressed: _selected.isEmpty ? null : _batchStatus,
                  child: const Text('批量改状态'),
                ),
                TextButton(
                  onPressed: _selected.isEmpty ? null : _batchDelete,
                  child: const Text('批量删除'),
                ),
              ],
            ),
          ),
        Expanded(
          child: RefreshIndicator(
            onRefresh: _refresh,
            child: AppPrefsScope.maybeOf(context)?.shelfView == 'list'
                ? _buildListContent()
                : _buildShelfContent(),
          ),
        ),
      ],
    );
  }

  Widget _buildStatusDropdown() {
    return _dropdownShell(
      DropdownButton<String>(
        value: _status,
        isExpanded: true,
        isDense: true,
        underline: const SizedBox.shrink(),
        iconSize: 18,
        style: TextStyle(fontSize: 12.5, color: kInk),
        items: <DropdownMenuItem<String>>[
          const DropdownMenuItem<String>(
            value: '',
            child: Text('全部状态', overflow: TextOverflow.ellipsis),
          ),
          ..._statusLabels.entries.map(
            (MapEntry<String, String> item) => DropdownMenuItem<String>(
              value: item.key,
              child: Text(item.value, overflow: TextOverflow.ellipsis),
            ),
          ),
        ],
        onChanged: _busy ? null : _selectStatus,
      ),
    );
  }

  Widget _buildSortDropdown() {
    return _dropdownShell(
      DropdownButton<String>(
        value: _sortChoice,
        isExpanded: true,
        isDense: true,
        underline: const SizedBox.shrink(),
        iconSize: 18,
        style: TextStyle(fontSize: 12.5, color: kInk),
        items: _sortLabels.entries
            .map(
              (MapEntry<String, String> item) => DropdownMenuItem<String>(
                value: item.key,
                child: Text(item.value, overflow: TextOverflow.ellipsis),
              ),
            )
            .toList(),
        onChanged: _busy ? null : _selectSort,
      ),
    );
  }

  Widget _dropdownShell(Widget child) {
    return Container(
      padding: const EdgeInsets.symmetric(horizontal: 10),
      decoration: BoxDecoration(
        color: kCard,
        borderRadius: BorderRadius.circular(10),
        border: Border.all(color: kLine),
      ),
      child: DropdownButtonHideUnderline(child: child),
    );
  }

  Widget _buildShelfContent() {
    if (_loading) {
      return const Center(child: CircularProgressIndicator(color: kPrimary));
    }
    final bool filtered = _query.isNotEmpty || _group.isNotEmpty || _status.isNotEmpty;
    if (_items.isEmpty) {
      return ListView(
        physics: const AlwaysScrollableScrollPhysics(),
        padding: const EdgeInsets.symmetric(vertical: 40, horizontal: 20),
        children: <Widget>[
          Icon(Icons.auto_stories_outlined, size: 46, color: kMuted),
          const SizedBox(height: 10),
          Text(
            filtered ? '没有符合条件的书' : '书架还是空的',
            textAlign: TextAlign.center,
            style: TextStyle(fontSize: 15, color: kInk, fontWeight: FontWeight.w600),
          ),
          const SizedBox(height: 6),
          Text(
            '可以从「推荐图书」加入书架，或在设置里导入本地 TXT / EPUB / PDF。',
            textAlign: TextAlign.center,
            style: TextStyle(fontSize: 12, color: kMuted, height: 1.5),
          ),
          const SizedBox(height: 14),
          OutlinedButton.icon(
            onPressed: _bridge == null ? null : _importLocal,
            icon: const Icon(Icons.file_upload_outlined, size: 18),
            label: const Text('导入本地文件'),
          ),
        ],
      );
    }
    final List<Widget> rows = <Widget>[];
    for (int i = 0; i < _items.length; i += 3) {
      final int end = (i + 3 > _items.length) ? _items.length : i + 3;
      rows.add(
        SizedBox(
          height: 214,
          child: ShelfBoard(
            items: _items.sublist(i, end),
            bridge: _bridge,
            onTapBook: (Map<String, dynamic> entry) {
              if (_selectionMode) {
                _toggleSelected(_intOf(entry['id']));
              } else {
                _openBook(entry);
              }
            },
            onLongPressBook: (Map<String, dynamic> entry) =>
                _showBookActions(entry),
            progressOf: _percentOf,
            overlayOf: _shelfOverlay,
          ),
        ),
      );
      rows.add(const SizedBox(height: 10));
    }
    return ListView(
      physics: const AlwaysScrollableScrollPhysics(),
      padding: EdgeInsets.fromLTRB(
          10, 4, 10, 96 + MediaQuery.viewPaddingOf(context).bottom),
      children: <Widget>[
        if (_error.isNotEmpty) ...<Widget>[
          _errorBox(_error),
          const SizedBox(height: 8),
        ],
        ...rows,
      ],
    );
  }

  Widget _buildListContent() {
    if (_loading) {
      return const Center(child: CircularProgressIndicator(color: kPrimary));
    }
    final bool filtered = _query.isNotEmpty || _group.isNotEmpty || _status.isNotEmpty;
    return ListView(
      physics: const AlwaysScrollableScrollPhysics(),
      padding: EdgeInsets.fromLTRB(
          12, 4, 12, 96 + MediaQuery.viewPaddingOf(context).bottom),
      children: <Widget>[
        if (_error.isNotEmpty) ...<Widget>[
          _errorBox(_error),
          const SizedBox(height: 8),
        ],
        if (_items.isEmpty && _error.isEmpty)
          Padding(
            padding: const EdgeInsets.symmetric(vertical: 48),
            child: Column(
              children: <Widget>[
                Icon(Icons.bookmarks_outlined, size: 40, color: kMuted),
                const SizedBox(height: 10),
                Text(
                  filtered ? '没有符合条件的书' : '书架还是空的',
                  style: TextStyle(fontSize: 14, color: kInk, fontWeight: FontWeight.w600),
                ),
                const SizedBox(height: 6),
                Padding(
                  padding: EdgeInsets.symmetric(horizontal: 24),
                  child: Text(
                    '可以从「书源」搜索后加入书架，或点右上角导入本地 TXT / EPUB / PDF。',
                    textAlign: TextAlign.center,
                    style: TextStyle(fontSize: 12, color: kMuted, height: 1.5),
                  ),
                ),
              ],
            ),
          ),
        ..._items.map(_buildCard),
      ],
    );
  }

  Widget _buildCard(Map<String, dynamic> entry) {
    final int id = _intOf(entry['id']);
    final bool selected = _selected.contains(id);
    final String title = _textOf(entry['title'], fallback: '未命名');
    final String author = _textOf(entry['author']);
    final String status = _textOf(entry['status'], fallback: 'want');
    final String groupName = _textOf(entry['group_name'], fallback: '默认');
    final String format = _textOf(entry['format']);
    final bool starred = _boolOf(entry['starred']);
    final double percent = _percentOf(entry);
    final int totalChapters = _intOf(entry['total_chapters']);
    final String category = _textOf(entry['category']);
    final int pct = percent.round();
    // v3.10 AC8：我在书架里给这本书的评分（0–5 星，含明确的零分）。
    final RatingPreload rating = ratingPreloadOf(entry);
    // v3.11 AC1：没文件没书源的书显示下载状态（下载中 / 排队第 N / 待下载）。
    final String downloadStatus = _downloadStatusOf(entry);

    return Container(
      margin: const EdgeInsets.only(bottom: 10),
      decoration: BoxDecoration(
        color: selected ? const Color(0xFFFBF1E5) : kCard,
        borderRadius: BorderRadius.circular(14),
        border: Border.all(color: selected ? kPrimary : kLine),
      ),
      child: InkWell(
        borderRadius: BorderRadius.circular(14),
        onTap: () {
          if (_selectionMode) {
            _toggleSelected(id);
          } else {
            _openBook(entry);
          }
        },
        onLongPress: () => _enterSelection(id),
        child: Padding(
          padding: const EdgeInsets.fromLTRB(10, 10, 6, 6),
          child: Column(
            crossAxisAlignment: CrossAxisAlignment.start,
            children: <Widget>[
              Row(
                crossAxisAlignment: CrossAxisAlignment.start,
                children: <Widget>[
                  if (_selectionMode)
                    Checkbox(
                      value: selected,
                      activeColor: kPrimary,
                      onChanged: (_) => _toggleSelected(id),
                    ),
                  Expanded(
                    child: Column(
                      crossAxisAlignment: CrossAxisAlignment.start,
                      children: <Widget>[
                        Text(
                          title,
                          style: TextStyle(
                            fontSize: 15.5,
                            fontWeight: FontWeight.w600,
                            color: kInk,
                            height: 1.3,
                          ),
                        ),
                        if (author.isNotEmpty) ...<Widget>[
                          const SizedBox(height: 3),
                          Text(author, style: TextStyle(fontSize: 12, color: kMuted)),
                        ],
                      ],
                    ),
                  ),
                  if (!_selectionMode)
                    IconButton(
                      onPressed: () => _toggleStar(entry),
                      tooltip: starred ? '取消星标' : '加星标',
                      visualDensity: VisualDensity.compact,
                      icon: Icon(
                        starred ? Icons.star_rounded : Icons.star_border_rounded,
                        size: 22,
                        color: starred ? kPrimary : kMuted,
                      ),
                    ),
                ],
              ),
              const SizedBox(height: 6),
              // v3.10 AC8：列表卡片上的评分行（未评分 / 我给了 N 星 / 我给了 0 星）。
              if (!_selectionMode) ...<Widget>[
                _shelfRatingLine(entry, rating),
                const SizedBox(height: 6),
              ],
              Wrap(
                spacing: 6,
                runSpacing: 5,
                crossAxisAlignment: WrapCrossAlignment.center,
                children: <Widget>[
                  if (format.isNotEmpty) InfoPill(text: format.toUpperCase()),
                  InfoPill(text: _statusLabel(status)),
                  if (groupName.isNotEmpty) InfoPill(text: groupName),
                  if (category.isNotEmpty) InfoPill(text: category),
                  // v3.11 AC1：没文件没书源的书显示下载状态 pill。
                  if (downloadStatus.isNotEmpty) InfoPill(text: downloadStatus),
                ],
              ),
              const SizedBox(height: 8),
              Padding(
                padding: const EdgeInsets.only(right: 6),
                child: Row(
                  children: <Widget>[
                    Expanded(
                      child: ClipRRect(
                        borderRadius: BorderRadius.circular(4),
                        child: LinearProgressIndicator(
                          value: (percent / 100).clamp(0.0, 1.0).toDouble(),
                          minHeight: 6,
                          backgroundColor: kLine,
                          color: kPrimary,
                        ),
                      ),
                    ),
                    const SizedBox(width: 8),
                    Text(
                      totalChapters > 0 ? '$pct% · 共 $totalChapters 章' : '$pct%',
                      style: TextStyle(fontSize: 11, color: kMuted),
                    ),
                  ],
                ),
              ),
              if (!_selectionMode)
                Row(
                  children: <Widget>[
                    TextButton.icon(
                      onPressed: () => _openBook(entry),
                      style: TextButton.styleFrom(
                        padding: const EdgeInsets.symmetric(horizontal: 4),
                        minimumSize: const Size(0, 34),
                      ),
                      icon: const Icon(Icons.menu_book_outlined, size: 17),
                      label: const Text('继续阅读', style: TextStyle(fontSize: 12.5)),
                    ),
                    const Spacer(),
                    PopupMenuButton<String>(
                      tooltip: '更多操作',
                      padding: EdgeInsets.zero,
                      onSelected: (String action) => _handleAction(entry, action),
                      itemBuilder: (BuildContext context) => const <PopupMenuEntry<String>>[
                        PopupMenuItem<String>(value: 'group', child: Text('改分组')),
                        PopupMenuItem<String>(value: 'status', child: Text('改状态')),
                        PopupMenuItem<String>(value: 'rate', child: Text('改评分')),
                        PopupMenuItem<String>(value: 'star', child: Text('切换星标')),
                        PopupMenuItem<String>(value: 'delete', child: Text('删除')),
                      ],
                    ),
                  ],
                ),
            ],
          ),
        ),
      ),
    );
  }

  void _handleAction(Map<String, dynamic> entry, String action) {
    if (action == 'group') {
      _editGroup(entry);
    } else if (action == 'status') {
      _editStatus(entry);
    } else if (action == 'rate') {
      _showRatingDialog(entry, ratingPreloadOf(entry));
    } else if (action == 'star') {
      _toggleStar(entry);
    } else if (action == 'delete') {
      _deleteEntry(entry);
    }
  }

  String _statusLabel(String status) => _statusLabels[status] ?? status;

  // ------------------------------------------------ v3.10 AC8 我的评分

  /// 卡片上的评分文案：未评分 / 我给了 N 星 / 我给了 0 星（文案口径与详情页一致）。
  String _shelfRatingText(RatingPreload rating) =>
      bookRatingLabel(rating.ratingSet, rating.userRating);

  /// 书架卡片上的评分行：显示「我给的评分」，点它或长按菜单可以改（含 0 星与清除）。
  ///
  /// 「未评分」与「我给了 0 星」是两种状态，视觉上必须不同：未评分是灰字，
  /// 已评分（哪怕 0 星）是主题色 + 星星排。
  Widget _shelfRatingLine(Map<String, dynamic> entry, RatingPreload rating) {
    final bool set = rating.ratingSet;
    final int stars = set ? rating.userRating.round().clamp(0, 5) : 0;
    return InkWell(
      key: ValueKey<String>('shelf-rate-${_intOf(entry['id'])}'),
      onTap: () => _showRatingDialog(entry, rating),
      borderRadius: BorderRadius.circular(6),
      child: Padding(
        padding: const EdgeInsets.symmetric(horizontal: 2),
        child: Row(
          mainAxisSize: MainAxisSize.min,
          children: <Widget>[
            for (int i = 1; i <= 5; i++)
              Icon(
                i <= stars ? Icons.star_rounded : Icons.star_border_rounded,
                size: 14,
                color: set ? kPrimary : kMuted,
              ),
            const SizedBox(width: 4),
            Text(
              _shelfRatingText(rating),
              style: TextStyle(fontSize: 11.5, color: set ? kInk : kMuted),
            ),
            const SizedBox(width: 2),
            Icon(
              Icons.edit_note_rounded,
              size: 13,
              color: kMuted,
            ),
          ],
        ),
      ),
    );
  }

  /// 仿真书架封面右下角的评分角标：实心星 + 星数；未评分时不显示角标。
  ///
  /// 长按封面走 [_showBookActions] 的「改评分」；角标本身只负责「看得见」。
  Widget? _shelfRatingBadge(Map<String, dynamic> entry) {
    final RatingPreload rating = ratingPreloadOf(entry);
    if (!rating.ratingSet) return null;
    final int stars = rating.userRating.round().clamp(0, 5);
    return Align(
      alignment: const Alignment(0.9, 0.94),
      child: Container(
        padding: const EdgeInsets.symmetric(horizontal: 6, vertical: 2),
        decoration: BoxDecoration(
          color: const Color(0xE6231C15),
          borderRadius: BorderRadius.circular(9),
        ),
        child: Row(
          mainAxisSize: MainAxisSize.min,
          children: <Widget>[
            const Icon(Icons.star_rounded, size: 11, color: kPrimary),
            const SizedBox(width: 2),
            Text('$stars',
                style: const TextStyle(fontSize: 10, fontWeight: FontWeight.w600)),
          ],
        ),
      ),
    );
  }

  // ------------------------------------------------ v3.11 AC1 下载状态

  /// 没文件没书源的书：显示下载状态（有任务「下载中 xx%」/「排队第 N」，没任务「待下载」）。
  ///
  /// 有本地文件或在线书源的书返回空串（不需要显示这个状态）。
  String _downloadStatusOf(Map<String, dynamic> entry) {
    final String filePath = _textOf(entry['file_path']);
    final String sourceId = _textOf(entry['source_id']);
    final String sourceUrl = _textOf(entry['source_url']);
    if (filePath.isNotEmpty || sourceId.isNotEmpty || sourceUrl.isNotEmpty) {
      return '';
    }
    final QueueJob? job = _queueJobOf(entry);
    if (job == null) return '待下载';
    if (job.state == 'queued') return '排队第 ${job.position}';
    if (job.state == 'running') {
      final int pct = (job.progress * 100).round().clamp(0, 100);
      return '下载中 $pct%';
    }
    return '待下载';
  }

  /// 下载状态小 pill（仿真书架封面左上角用）。
  Widget _downloadPill(String status) {
    return Positioned(
      left: 4,
      top: 4,
      child: Container(
        padding: const EdgeInsets.symmetric(horizontal: 6, vertical: 2),
        decoration: BoxDecoration(
          color: const Color(0xE6231C15),
          borderRadius: BorderRadius.circular(9),
        ),
        child: Text(
          status,
          style: const TextStyle(
              fontSize: 10, fontWeight: FontWeight.w600, color: Colors.white),
        ),
      ),
    );
  }

  /// 仿真书架封面的 overlay：评分角标 + 下载状态 pill（两者可同时出现）。
  Widget? _shelfOverlay(Map<String, dynamic> entry) {
    final Widget? rating = _shelfRatingBadge(entry);
    final String status = _downloadStatusOf(entry);
    if (status.isEmpty) return rating;
    final Widget pill = _downloadPill(status);
    if (rating == null) return pill;
    return Stack(children: <Widget>[rating, pill]);
  }

  /// 小对话框：复用详情页的星级控件（[BookRating]），选完立刻写库并刷新卡片。
  Future<void> _showRatingDialog(Map<String, dynamic> entry, RatingPreload rating) async {
    final NativeBridge? bridge = _bridge;
    if (bridge == null) {
      _showSnack('需要 Rust 引擎');
      return;
    }
    final String title = _textOf(entry['title'], fallback: '未命名');
    await showDialog<void>(
      context: context,
      builder: (BuildContext dialogContext) => AlertDialog(
        title: Text(title, style: const TextStyle(fontSize: 15)),
        content: Column(
          mainAxisSize: MainAxisSize.min,
          crossAxisAlignment: CrossAxisAlignment.start,
          children: <Widget>[
            Text('点星星打分（0 星也算打过）；点「清除」回到未评分。',
                style: const TextStyle(fontSize: 11.5, height: 1.5)),
            const SizedBox(height: 10),
            BookRating(
              bookId: rating.bookId,
              ratingSet: rating.ratingSet,
              userRating: rating.userRating,
              bridge: bridge,
              starSize: 24,
              onChanged: () => setState(() {}),
            ),
          ],
        ),
      ),
    );
    // 对话框关掉后按最新的条目数据重画一次（评分状态在 _items 里）。
    await _loadItems();
  }

  Widget _errorBox(String message) {
    return Container(
      padding: const EdgeInsets.all(12),
      decoration: BoxDecoration(
        color: const Color(0xFFF7E3DF),
        borderRadius: BorderRadius.circular(12),
      ),
      child: Row(
        crossAxisAlignment: CrossAxisAlignment.start,
        children: <Widget>[
          const Icon(Icons.error_outline, size: 18, color: kDanger),
          const SizedBox(width: 8),
          Expanded(
            child: Text(message, style: const TextStyle(fontSize: 12, color: kDanger, height: 1.5)),
          ),
        ],
      ),
    );
  }

  void _showSnack(String message) {
    if (!mounted) return;
    ScaffoldMessenger.of(context).showSnackBar(SnackBar(content: Text(message)));
  }
}

String _textOf(Object? raw, {String fallback = ''}) {
  final String text = raw == null ? '' : '$raw';
  return text.isEmpty ? fallback : text;
}

int _intOf(Object? raw) {
  if (raw is num) return raw.toInt();
  if (raw is String) return int.tryParse(raw) ?? 0;
  return 0;
}

double _doubleOf(Object? raw) {
  if (raw is num) return raw.toDouble();
  if (raw is String) return double.tryParse(raw) ?? 0;
  return 0;
}

bool _boolOf(Object? raw) {
  if (raw is bool) return raw;
  if (raw is num) return raw != 0;
  if (raw is String) return raw == 'true' || raw == '1';
  return false;
}

/// 书架里的 `progress` 是 0~100 的百分比（与桌面端一致）；
/// 在线书没有百分比时按章节数估算。
double _percentOf(Map<String, dynamic> entry) {
  // 库里的 progress 是 0~1 的小数（与桌面端一致），界面按百分比显示。
  final double raw = (_doubleOf(entry['progress']) * 100).clamp(0.0, 100.0).toDouble();
  if (raw > 0) return raw;
  final String format = _textOf(entry['format']).toLowerCase();
  final int total = _intOf(entry['total_chapters']);
  final int current = _intOf(entry['current_chapter']);
  if (format == 'online' && total > 0 && current > 0) {
    return (current / total * 100).clamp(0.0, 100.0).toDouble();
  }
  return 0;
}

int _countOf(Object? raw, {int fallback = 0}) {
  if (raw is num) return raw.toInt();
  if (raw is List) return raw.length;
  return fallback;
}
