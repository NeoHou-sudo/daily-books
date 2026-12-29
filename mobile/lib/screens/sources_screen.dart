import 'package:file_selector/file_selector.dart';
import 'package:flutter/material.dart';
import 'package:flutter/services.dart';

import '../rust/native_bridge.dart';
import '../theme/app_theme.dart';
import 'reader_screen.dart';

/// 书源管理：列表（启停 / 删除）、导入 JSON（粘贴 / 文件）、在线搜索与目录阅读。
///
/// 所有网络抓取都在 Rust 引擎里完成；引擎不可用时显示提示，不影响旧功能。
class SourcesScreen extends StatefulWidget {
  const SourcesScreen({super.key, this.bridge});

  final NativeBridge? bridge;

  @override
  State<SourcesScreen> createState() => _SourcesScreenState();
}

class _SourcesScreenState extends State<SourcesScreen> {
  final TextEditingController _keywordController = TextEditingController();

  List<Map<String, dynamic>> _sources = const <Map<String, dynamic>>[];
  bool _loading = true;
  bool _busy = false;
  bool _importing = false;
  String _error = '';

  String _selectedSourceId = '';
  bool _searching = false;
  String _searchError = '';
  String _lastKeyword = '';
  List<Map<String, dynamic>> _results = const <Map<String, dynamic>>[];
  final Set<String> _adding = <String>{};

  NativeBridge? get _bridge {
    final NativeBridge? bridge = widget.bridge;
    if (bridge == null || !bridge.available) return null;
    return bridge;
  }

  @override
  void initState() {
    super.initState();
    if (_bridge != null) {
      _loadSources();
    } else {
      _loading = false;
    }
  }

  @override
  void dispose() {
    _keywordController.dispose();
    super.dispose();
  }

  bool _isSourceEnabled(Map<String, dynamic> source) {
    final Object? raw = source['enabled'];
    return raw == null || _boolOf(raw);
  }

  List<Map<String, dynamic>> _enabledSources() {
    return _sources
        .where((Map<String, dynamic> source) =>
            _isSourceEnabled(source) && _textOf(source['id']).isNotEmpty)
        .toList(growable: false);
  }

  void _syncSelectedSource() {
    final List<Map<String, dynamic>> enabled = _enabledSources();
    if (enabled.isEmpty) {
      _selectedSourceId = '';
      return;
    }
    if (enabled.any((Map<String, dynamic> source) => _textOf(source['id']) == _selectedSourceId)) {
      return;
    }
    _selectedSourceId = _textOf(enabled.first['id']);
  }

  Future<void> _loadSources() async {
    final NativeBridge? bridge = _bridge;
    if (bridge == null) return;
    if (!_loading || _error.isNotEmpty) {
      setState(() {
        _error = '';
        if (_sources.isEmpty) _loading = true;
      });
    }
    final Map<String, dynamic> res = await bridge.call('sources.list');
    if (!mounted) return;
    if (res['ok'] == true) {
      final List<Map<String, dynamic>> sources = res['items'] is List
          ? (res['items'] as List)
              .whereType<Map>()
              .map((Map e) => Map<String, dynamic>.from(e))
              .toList(growable: false)
          : <Map<String, dynamic>>[];
      final String previous = _selectedSourceId;
      setState(() {
        _loading = false;
        _error = '';
        _sources = sources;
        _syncSelectedSource();
        if (_selectedSourceId != previous) {
          _results = const <Map<String, dynamic>>[];
          _searchError = '';
          _lastKeyword = '';
        }
      });
    } else {
      setState(() {
        _loading = false;
        _error = '${res['error'] ?? '加载书源失败'}';
      });
    }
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
      await _loadSources();
    } else {
      setState(() => _loading = false);
      _showSnack(bridge.lastError.isEmpty ? '仍未连接到 Rust 引擎' : bridge.lastError);
    }
  }

  Future<void> _toggleSource(Map<String, dynamic> source, bool enabled) async {
    final NativeBridge? bridge = _bridge;
    if (bridge == null) return;
    final String id = _textOf(source['id']);
    if (id.isEmpty) return;
    setState(() => _busy = true);
    final Map<String, dynamic> res = await bridge.call('sources.toggle', <String, dynamic>{
      'id': id,
      'enabled': enabled,
    });
    if (!mounted) return;
    setState(() => _busy = false);
    if (res['ok'] == true) {
      await _loadSources();
    } else {
      _showSnack('操作失败：${res['error'] ?? '未知错误'}');
    }
  }

  Future<void> _deleteSource(Map<String, dynamic> source) async {
    final NativeBridge? bridge = _bridge;
    if (bridge == null) return;
    final String id = _textOf(source['id']);
    if (id.isEmpty) return;
    final String name = _textOf(source['name'], fallback: '未命名书源');
    final bool confirmed = await _confirm(
      '删除书源',
      '确定删除「$name」吗？已加入书架的书不受影响。',
      '删除',
    );
    if (!confirmed || !mounted) return;
    setState(() => _busy = true);
    final Map<String, dynamic> res = await bridge.call('sources.delete', <String, dynamic>{'id': id});
    if (!mounted) return;
    setState(() {
      _busy = false;
      if (_selectedSourceId == id) {
        _selectedSourceId = '';
        _results = const <Map<String, dynamic>>[];
        _searchError = '';
        _lastKeyword = '';
      }
    });
    if (res['ok'] == true) {
      _showSnack('已删除「$name」');
      await _loadSources();
    } else {
      _showSnack('删除失败：${res['error'] ?? '未知错误'}');
    }
  }

  // ------------------------------------------------------------ 导入

  Future<void> _importFromPaste() async {
    final NativeBridge? bridge = _bridge;
    if (bridge == null) {
      _showSnack('需要 Rust 引擎');
      return;
    }
    final TextEditingController controller = TextEditingController();
    final String? text = await showDialog<String>(
      context: context,
      builder: (BuildContext dialogContext) {
        return AlertDialog(
          title: const Text('粘贴书源 JSON'),
          content: SingleChildScrollView(
            child: SizedBox(
              width: double.maxFinite,
              child: Column(
                mainAxisSize: MainAxisSize.min,
                crossAxisAlignment: CrossAxisAlignment.start,
                children: <Widget>[
                  Text(
                    '粘贴单个书源对象或书源数组（兼容「阅读 / Legado」精简字段）。',
                    style: TextStyle(fontSize: 12, color: kMuted, height: 1.5),
                  ),
                  const SizedBox(height: 8),
                  TextField(
                    controller: controller,
                    minLines: 4,
                    maxLines: 8,
                    style: const TextStyle(fontSize: 12, fontFamily: 'monospace'),
                    decoration: const InputDecoration(
                      hintText: '{ "name": "示例书源", ... }',
                      border: OutlineInputBorder(),
                      isDense: true,
                    ),
                  ),
                  Align(
                    alignment: Alignment.centerRight,
                    child: TextButton.icon(
                      onPressed: () async {
                        final ClipboardData? data = await Clipboard.getData('text/plain');
                        if (!dialogContext.mounted) return;
                        final String clip = data?.text ?? '';
                        if (clip.trim().isEmpty) {
                          _showSnack('剪贴板里没有内容');
                          return;
                        }
                        controller.text = clip;
                      },
                      icon: const Icon(Icons.content_paste_rounded, size: 16),
                      label: const Text('从剪贴板粘贴'),
                    ),
                  ),
                ],
              ),
            ),
          ),
          actions: <Widget>[
            TextButton(
              onPressed: () => Navigator.of(dialogContext).pop(),
              child: const Text('取消'),
            ),
            TextButton(
              onPressed: () => Navigator.of(dialogContext).pop(controller.text),
              child: const Text('导入'),
            ),
          ],
        );
      },
    );
    controller.dispose();
    if (!mounted || text == null) return;
    await _importJson(text);
  }

  Future<void> _importFromFile() async {
    final NativeBridge? bridge = _bridge;
    if (bridge == null) {
      _showSnack('需要 Rust 引擎');
      return;
    }
    try {
      const XTypeGroup group = XTypeGroup(label: 'JSON', extensions: <String>['json']);
      final XFile? file = await openFile(acceptedTypeGroups: <XTypeGroup>[group]);
      if (file == null) return;
      final String text = await file.readAsString();
      if (!mounted) return;
      await _importJson(text);
    } catch (error) {
      if (!mounted) return;
      _showSnack('读取文件失败：$error');
    }
  }

  Future<void> _importJson(String raw) async {
    final NativeBridge? bridge = _bridge;
    if (bridge == null) {
      _showSnack('需要 Rust 引擎');
      return;
    }
    final String text = raw.trim();
    if (text.isEmpty) {
      _showSnack('没有可导入的 JSON 内容');
      return;
    }
    setState(() => _importing = true);
    final Map<String, dynamic> res = await bridge.call('sources.import', <String, dynamic>{
      'rule_json': text,
    });
    if (!mounted) return;
    setState(() => _importing = false);
    if (res['ok'] == true) {
      final int imported = _countOf(res['imported']);
      final int skipped = _countOf(res['skipped']);
      final String errors = _formatErrors(res['errors']);
      _showSnack('书源导入完成：新增 $imported 个，跳过 $skipped 个${errors.isEmpty ? '' : '；$errors'}');
      await _loadSources();
    } else {
      _showSnack('导入失败：${res['error'] ?? '书源 JSON 无法解析'}');
    }
  }

  // ------------------------------------------------------------ 搜索与阅读

  Future<void> _search() async {
    if (_searching) return;
    final NativeBridge? bridge = _bridge;
    if (bridge == null) {
      _showSnack('需要 Rust 引擎');
      return;
    }
    if (_selectedSourceId.isEmpty) {
      _showSnack('请先选择书源');
      return;
    }
    final String keyword = _keywordController.text.trim();
    if (keyword.isEmpty) {
      _showSnack('请输入搜索关键词');
      return;
    }
    FocusScope.of(context).unfocus();
    setState(() {
      _searching = true;
      _searchError = '';
      _lastKeyword = keyword;
    });
    final Map<String, dynamic> res = await bridge.call('sources.search', <String, dynamic>{
      'source_id': _selectedSourceId,
      'keyword': keyword,
    });
    if (!mounted) return;
    if (res['ok'] == true) {
      final List<Map<String, dynamic>> items = res['items'] is List
          ? (res['items'] as List)
              .whereType<Map>()
              .map((Map e) => Map<String, dynamic>.from(e))
              .toList(growable: false)
          : <Map<String, dynamic>>[];
      setState(() {
        _searching = false;
        _results = items;
        _searchError = items.isEmpty ? '没有搜到结果，换个关键词或书源试试。' : '';
      });
    } else {
      setState(() {
        _searching = false;
        _results = const <Map<String, dynamic>>[];
        _searchError = '搜索失败：${res['error'] ?? '未知错误'}';
      });
    }
  }

  String _bookKey(Map<String, dynamic> book) {
    final String sourceId = _textOf(book['source_id'], fallback: _selectedSourceId);
    final String bookUrl = _textOf(book['book_url']);
    return '$sourceId|$bookUrl';
  }

  Future<void> _addToShelf(Map<String, dynamic> book) async {
    final NativeBridge? bridge = _bridge;
    if (bridge == null) {
      _showSnack('需要 Rust 引擎');
      return;
    }
    final String key = _bookKey(book);
    if (_adding.contains(key)) return;
    final String sourceId = _textOf(book['source_id'], fallback: _selectedSourceId);
    final String bookUrl = _textOf(book['book_url']);
    if (sourceId.isEmpty || bookUrl.isEmpty) {
      _showSnack('缺少书源或书籍地址，无法加入书架');
      return;
    }
    final String title = _textOf(book['title'], fallback: '未命名');
    setState(() => _adding.add(key));
    final Map<String, dynamic> res = await bridge.call('bookshelf.add', <String, dynamic>{
      'title': title,
      'author': _textOf(book['author']),
      'cover': _textOf(book['cover']),
      'category': _textOf(book['kind']),
      'format': 'online',
      'source_id': sourceId,
      'source_url': bookUrl,
      'status': 'want',
    });
    if (!mounted) return;
    setState(() => _adding.remove(key));
    if (res['ok'] == true) {
      _showSnack('已加入书架：$title');
    } else {
      _showSnack('加入书架失败：${res['error'] ?? '未知错误'}');
    }
  }

  Future<void> _showToc(Map<String, dynamic> book) async {
    final NativeBridge? bridge = _bridge;
    if (bridge == null) {
      _showSnack('需要 Rust 引擎');
      return;
    }
    final String sourceId = _textOf(book['source_id'], fallback: _selectedSourceId);
    final String bookUrl = _textOf(book['book_url']);
    if (sourceId.isEmpty || bookUrl.isEmpty) {
      _showSnack('缺少书源或书籍地址，无法查看目录');
      return;
    }
    await showModalBottomSheet<void>(
      context: context,
      isScrollControlled: true,
      backgroundColor: kCard,
      shape: const RoundedRectangleBorder(
        borderRadius: BorderRadius.vertical(top: Radius.circular(18)),
      ),
      builder: (BuildContext sheetContext) {
        return _TocSheet(
          bridge: bridge,
          sourceId: sourceId,
          bookUrl: bookUrl,
          book: book,
          onRead: (int chapterIndex) async {
            Navigator.of(sheetContext).pop();
            await _openOnlineReader(
              sourceId,
              bookUrl,
              chapterIndex,
              title: _textOf(book['title']),
              author: _textOf(book['author']),
            );
          },
          onAdd: () {
            Navigator.of(sheetContext).pop();
            _addToShelf(book);
          },
        );
      },
    );
  }

  Future<void> _openOnlineReader(
    String sourceId,
    String bookUrl,
    int chapterIndex, {
    String title = '',
    String author = '',
  }) async {
    final NativeBridge? bridge = _bridge;
    if (bridge == null || !mounted) return;
    await Navigator.of(context).push(
      MaterialPageRoute<void>(
        builder: (BuildContext context) => ReaderScreen(
          bridge: bridge,
          sourceId: sourceId,
          bookUrl: bookUrl,
          chapter: chapterIndex,
          title: title,
          author: author,
        ),
      ),
    );
  }

  // ------------------------------------------------------------ 界面

  @override
  Widget build(BuildContext context) {
    return Scaffold(
      appBar: AppBar(
        title: const Text('书源'),
        actions: <Widget>[
          IconButton(
            onPressed: _bridge == null ? null : _loadSources,
            tooltip: '刷新',
            icon: const Icon(Icons.refresh),
          ),
        ],
      ),
      body: _bridge == null ? _buildUnavailable() : _buildBody(),
    );
  }

  Widget _buildUnavailable() {
    final String detail = (widget.bridge != null && widget.bridge!.lastError.isNotEmpty)
        ? widget.bridge!.lastError
        : '未加载 libdailybooks.so，书源管理与在线搜索暂不可用。旧书单和线上书库仍可正常使用。';
    return Center(
      child: Padding(
        padding: const EdgeInsets.all(24),
        child: Column(
          mainAxisSize: MainAxisSize.min,
          children: <Widget>[
            Icon(Icons.explore_outlined, size: 40, color: kMuted),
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
    return RefreshIndicator(
      onRefresh: _loadSources,
      child: ListView(
        physics: const AlwaysScrollableScrollPhysics(),
        padding: const EdgeInsets.fromLTRB(12, 8, 12, 28),
        children: <Widget>[
          _buildSourcesCard(),
          _buildImportCard(),
          _buildSearchCard(),
        ],
      ),
    );
  }

  Widget _buildSourcesCard() {
    final List<Widget> children = <Widget>[];
    if (_loading) {
      children.add(
        const Padding(
          padding: EdgeInsets.symmetric(vertical: 16),
          child: Center(child: CircularProgressIndicator(color: kPrimary)),
        ),
      );
    }
    if (_error.isNotEmpty) {
      children.add(_errorBox(_error));
      children.add(const SizedBox(height: 8));
    }
    if (_busy) {
      children.add(
        const Padding(
          padding: EdgeInsets.only(bottom: 6),
          child: LinearProgressIndicator(color: kPrimary),
        ),
      );
    }
    if (!_loading && _sources.isEmpty && _error.isEmpty) {
      children.add(
        Text(
          '还没有书源。在下方导入 JSON 书源规则后，即可启用并在线搜索。',
          style: TextStyle(fontSize: 12, color: kMuted, height: 1.5),
        ),
      );
    }
    for (int i = 0; i < _sources.length; i++) {
      final Map<String, dynamic> source = _sources[i];
      final String name = _textOf(source['name'], fallback: '未命名书源');
      final String group = _textOf(source['group_name']);
      final bool enabled = _isSourceEnabled(source);
      if (i > 0) children.add(Divider(height: 1, color: kLine));
      children.add(
        Row(
          children: <Widget>[
            Expanded(
              child: Padding(
                padding: const EdgeInsets.symmetric(vertical: 8),
                child: Column(
                  crossAxisAlignment: CrossAxisAlignment.start,
                  children: <Widget>[
                    Text(
                      name,
                      style: TextStyle(
                        fontSize: 14,
                        color: kInk,
                        fontWeight: FontWeight.w600,
                      ),
                    ),
                    const SizedBox(height: 2),
                    Text(
                      group.isEmpty ? '分组：默认' : '分组：$group',
                      style: TextStyle(fontSize: 11, color: kMuted),
                    ),
                  ],
                ),
              ),
            ),
            Switch(
              value: enabled,
              activeColor: kPrimary,
              onChanged: _busy ? null : (bool value) => _toggleSource(source, value),
            ),
            IconButton(
              onPressed: _busy ? null : () => _deleteSource(source),
              tooltip: '删除',
              icon: Icon(Icons.delete_outline, size: 20, color: kMuted),
            ),
          ],
        ),
      );
    }
    return _card('书源列表', children);
  }

  Widget _buildImportCard() {
    return _card('导入书源', <Widget>[
      Row(
        children: <Widget>[
          Expanded(
            child: OutlinedButton.icon(
              onPressed: _importing ? null : _importFromPaste,
              icon: const Icon(Icons.content_paste_rounded, size: 18),
              label: const Text('粘贴 JSON'),
            ),
          ),
          const SizedBox(width: 8),
          Expanded(
            child: OutlinedButton.icon(
              onPressed: _importing ? null : _importFromFile,
              icon: const Icon(Icons.file_open_outlined, size: 18),
              label: const Text('选择 JSON 文件'),
            ),
          ),
        ],
      ),
      if (_importing)
        const Padding(
          padding: EdgeInsets.only(top: 8),
          child: LinearProgressIndicator(color: kPrimary),
        ),
      const SizedBox(height: 6),
      Text(
        '支持单个书源对象或书源数组（兼容「阅读 / Legado」精简规则格式）。导入成功后可在上方列表启用。',
        style: TextStyle(fontSize: 11, color: kMuted, height: 1.5),
      ),
    ]);
  }

  Widget _buildSearchCard() {
    final List<Map<String, dynamic>> enabled = _enabledSources();
    final List<Widget> children = <Widget>[
      _buildSourceDropdown(enabled),
      const SizedBox(height: 8),
      TextField(
        controller: _keywordController,
        textInputAction: TextInputAction.search,
        onSubmitted: (_) => _search(),
        decoration: InputDecoration(
          hintText: '输入书名或作者',
          prefixIcon: Icon(Icons.search, size: 20, color: kMuted),
          isDense: true,
          filled: true,
          fillColor: kPaper,
          contentPadding: const EdgeInsets.symmetric(horizontal: 12, vertical: 10),
          hintStyle: TextStyle(fontSize: 13, color: kMuted),
          border: OutlineInputBorder(
            borderRadius: BorderRadius.circular(10),
            borderSide: BorderSide(color: kLine),
          ),
          enabledBorder: OutlineInputBorder(
            borderRadius: BorderRadius.circular(10),
            borderSide: BorderSide(color: kLine),
          ),
          focusedBorder: OutlineInputBorder(
            borderRadius: BorderRadius.circular(10),
            borderSide: const BorderSide(color: kPrimary),
          ),
        ),
      ),
      const SizedBox(height: 8),
      SizedBox(
        width: double.infinity,
        child: OutlinedButton.icon(
          onPressed: _searching || enabled.isEmpty ? null : _search,
          icon: const Icon(Icons.search, size: 18),
          label: Text(_searching ? '搜索中…' : '搜索'),
        ),
      ),
      if (_searching)
        const Padding(
          padding: EdgeInsets.only(top: 8),
          child: LinearProgressIndicator(color: kPrimary),
        ),
      if (_searchError.isNotEmpty) ...<Widget>[
        const SizedBox(height: 8),
        Text(
          _searchError,
          style: const TextStyle(fontSize: 12, color: kDanger, height: 1.4),
        ),
      ],
      if (_results.isNotEmpty) ...<Widget>[
        const SizedBox(height: 10),
        Text(
          '搜索结果：${_results.length} 条${_lastKeyword.isEmpty ? '' : '（$_lastKeyword）'}',
          style: TextStyle(fontSize: 12, color: kMuted),
        ),
        const SizedBox(height: 6),
        ..._results.map(_buildResultCard),
      ],
    ];
    return _card('在线搜索', children);
  }

  Widget _buildSourceDropdown(List<Map<String, dynamic>> enabled) {
    if (enabled.isEmpty) {
      return Text(
        '没有启用的书源，请先导入并启用至少一个书源。',
        style: TextStyle(fontSize: 12, color: kMuted, height: 1.5),
      );
    }
    final bool hasSelected = enabled.any(
      (Map<String, dynamic> source) => _textOf(source['id']) == _selectedSourceId,
    );
    return Container(
      padding: const EdgeInsets.symmetric(horizontal: 10),
      decoration: BoxDecoration(
        color: kPaper,
        borderRadius: BorderRadius.circular(10),
        border: Border.all(color: kLine),
      ),
      child: DropdownButtonHideUnderline(
        child: DropdownButton<String>(
          value: hasSelected ? _selectedSourceId : null,
          isExpanded: true,
          isDense: true,
          hint: Text('选择书源', style: TextStyle(fontSize: 13, color: kMuted)),
          iconSize: 20,
          style: TextStyle(fontSize: 13, color: kInk),
          items: enabled.map((Map<String, dynamic> source) {
            final String id = _textOf(source['id']);
            final String name = _textOf(source['name'], fallback: id);
            return DropdownMenuItem<String>(
              value: id,
              child: Text(name, overflow: TextOverflow.ellipsis),
            );
          }).toList(),
          onChanged: _searching
              ? null
              : (String? id) => setState(() {
                    _selectedSourceId = id ?? '';
                    _results = const <Map<String, dynamic>>[];
                    _searchError = '';
                    _lastKeyword = '';
                  }),
        ),
      ),
    );
  }

  Widget _buildResultCard(Map<String, dynamic> item) {
    final String title = _textOf(item['title'], fallback: '未命名');
    final String author = _textOf(item['author']);
    final String kind = _textOf(item['kind']);
    final String lastChapter = _textOf(item['last_chapter']);
    final String intro = _textOf(item['intro']);
    final String key = _bookKey(item);
    final bool adding = _adding.contains(key);

    final List<String> meta = <String>[];
    if (author.isNotEmpty) meta.add(author);
    if (kind.isNotEmpty) meta.add(kind);
    if (lastChapter.isNotEmpty) meta.add('最新：$lastChapter');

    return Container(
      margin: const EdgeInsets.only(bottom: 8),
      padding: const EdgeInsets.fromLTRB(10, 10, 10, 6),
      decoration: BoxDecoration(
        color: kPaper,
        borderRadius: BorderRadius.circular(12),
        border: Border.all(color: kLine),
      ),
      child: Column(
        crossAxisAlignment: CrossAxisAlignment.start,
        children: <Widget>[
          Text(
            title,
            style: TextStyle(
              fontSize: 14.5,
              fontWeight: FontWeight.w600,
              color: kInk,
              height: 1.3,
            ),
          ),
          if (meta.isNotEmpty) ...<Widget>[
            const SizedBox(height: 3),
            Text(
              meta.join(' · '),
              style: TextStyle(fontSize: 11.5, color: kMuted, height: 1.4),
            ),
          ],
          if (intro.isNotEmpty) ...<Widget>[
            const SizedBox(height: 5),
            Text(
              intro,
              maxLines: 2,
              overflow: TextOverflow.ellipsis,
              style: TextStyle(fontSize: 12, color: kInk, height: 1.4),
            ),
          ],
          Row(
            children: <Widget>[
              TextButton.icon(
                onPressed: () => _showToc(item),
                style: TextButton.styleFrom(
                  padding: const EdgeInsets.symmetric(horizontal: 6),
                  minimumSize: const Size(0, 34),
                ),
                icon: const Icon(Icons.list_alt_rounded, size: 17),
                label: const Text('查看目录', style: TextStyle(fontSize: 12.5)),
              ),
              const Spacer(),
              OutlinedButton.icon(
                onPressed: adding ? null : () => _addToShelf(item),
                style: OutlinedButton.styleFrom(
                  padding: const EdgeInsets.symmetric(horizontal: 8),
                  minimumSize: const Size(0, 34),
                ),
                icon: const Icon(Icons.bookmark_add_outlined, size: 16),
                label: Text(adding ? '加入中…' : '加入书架', style: const TextStyle(fontSize: 12.5)),
              ),
            ],
          ),
        ],
      ),
    );
  }

  Widget _card(String title, List<Widget> children) {
    return Container(
      margin: const EdgeInsets.only(bottom: 14),
      padding: const EdgeInsets.fromLTRB(14, 12, 14, 8),
      decoration: BoxDecoration(
        color: kCard,
        borderRadius: BorderRadius.circular(16),
        border: Border.all(color: kLine),
      ),
      child: Column(
        crossAxisAlignment: CrossAxisAlignment.start,
        children: <Widget>[
          Text(title, style: TextStyle(fontSize: 12, color: kMuted, letterSpacing: 1)),
          const SizedBox(height: 6),
          ...children,
        ],
      ),
    );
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

  void _showSnack(String message) {
    if (!mounted) return;
    ScaffoldMessenger.of(context).showSnackBar(SnackBar(content: Text(message)));
  }
}

/// 目录弹层：加载 `sources.toc`，点章节跳阅读器。
class _TocSheet extends StatefulWidget {
  const _TocSheet({
    required this.bridge,
    required this.sourceId,
    required this.bookUrl,
    required this.book,
    required this.onRead,
    required this.onAdd,
  });

  final NativeBridge bridge;
  final String sourceId;
  final String bookUrl;
  final Map<String, dynamic> book;
  final Future<void> Function(int chapterIndex) onRead;
  final VoidCallback onAdd;

  @override
  State<_TocSheet> createState() => _TocSheetState();
}

class _TocSheetState extends State<_TocSheet> {
  bool _loading = true;
  bool _closing = false;
  String _error = '';
  List<Map<String, dynamic>> _chapters = const <Map<String, dynamic>>[];

  @override
  void initState() {
    super.initState();
    _load(initial: true);
  }

  void _openChapter(int index) {
    if (_closing) return;
    _closing = true;
    widget.onRead(index);
  }

  void _addToShelf() {
    if (_closing) return;
    _closing = true;
    widget.onAdd();
  }

  Future<void> _load({bool initial = false}) async {
    if (initial) {
      _loading = true;
      _error = '';
    } else {
      setState(() {
        _loading = true;
        _error = '';
      });
    }
    final Map<String, dynamic> res = await widget.bridge.call('sources.toc', <String, dynamic>{
      'source_id': widget.sourceId,
      'book_url': widget.bookUrl,
    });
    if (!mounted) return;
    if (res['ok'] == true) {
      final List<Map<String, dynamic>> chapters = res['chapters'] is List
          ? (res['chapters'] as List)
              .whereType<Map>()
              .map((Map e) => Map<String, dynamic>.from(e))
              .toList(growable: false)
          : <Map<String, dynamic>>[];
      setState(() {
        _chapters = chapters;
        _loading = false;
      });
    } else {
      setState(() {
        _error = '${res['error'] ?? '加载目录失败'}';
        _loading = false;
      });
    }
  }

  @override
  Widget build(BuildContext context) {
    final double height = MediaQuery.of(context).size.height * 0.72;
    final String title = _textOf(widget.book['title'], fallback: '目录');
    final String author = _textOf(widget.book['author']);
    return SafeArea(
      child: SizedBox(
        height: height,
        child: Column(
          children: <Widget>[
            Padding(
              padding: const EdgeInsets.fromLTRB(16, 12, 4, 8),
              child: Row(
                children: <Widget>[
                  Expanded(
                    child: Column(
                      crossAxisAlignment: CrossAxisAlignment.start,
                      children: <Widget>[
                        Text(
                          title,
                          style: TextStyle(
                            fontSize: 16,
                            fontWeight: FontWeight.w600,
                            color: kInk,
                          ),
                          maxLines: 2,
                          overflow: TextOverflow.ellipsis,
                        ),
                        if (author.isNotEmpty) ...<Widget>[
                          const SizedBox(height: 3),
                          Text(author, style: TextStyle(fontSize: 12, color: kMuted)),
                        ],
                      ],
                    ),
                  ),
                  TextButton.icon(
                    onPressed: _addToShelf,
                    icon: const Icon(Icons.bookmark_add_outlined, size: 18),
                    label: const Text('加入书架'),
                  ),
                  IconButton(
                    onPressed: () => Navigator.of(context).pop(),
                    tooltip: '关闭',
                    icon: const Icon(Icons.close),
                  ),
                ],
              ),
            ),
            Divider(height: 1, color: kLine),
            Expanded(child: _buildBody()),
          ],
        ),
      ),
    );
  }

  Widget _buildBody() {
    if (_loading) {
      return const Center(child: CircularProgressIndicator(color: kPrimary));
    }
    if (_error.isNotEmpty) {
      return Center(
        child: Padding(
          padding: const EdgeInsets.all(24),
          child: Column(
            mainAxisSize: MainAxisSize.min,
            children: <Widget>[
              Text(
                _error,
                textAlign: TextAlign.center,
                style: const TextStyle(fontSize: 12, color: kDanger, height: 1.5),
              ),
              const SizedBox(height: 10),
              OutlinedButton.icon(
                onPressed: () => _load(),
                icon: const Icon(Icons.refresh, size: 18),
                label: const Text('重试'),
              ),
            ],
          ),
        ),
      );
    }
    if (_chapters.isEmpty) {
      return Center(
        child: Text('目录为空', style: TextStyle(fontSize: 13, color: kMuted)),
      );
    }
    return ListView.separated(
      itemCount: _chapters.length,
      separatorBuilder: (BuildContext context, int index) =>
          Divider(height: 1, color: kLine),
      itemBuilder: (BuildContext context, int position) {
        final Map<String, dynamic> chapter = _chapters[position];
        final int index = chapter['index'] is num
            ? (chapter['index'] as num).toInt()
            : (int.tryParse('${chapter['index'] ?? ''}') ?? position);
        final String name = _textOf(
          chapter['title'],
          fallback: _textOf(chapter['chapter_name'], fallback: '第 ${index + 1} 章'),
        );
        final bool isVolume = _boolOf(chapter['is_volume']);
        if (isVolume) {
          return Padding(
            padding: const EdgeInsets.fromLTRB(16, 12, 16, 6),
            child: Text(
              name,
              style: TextStyle(
                fontSize: 13,
                fontWeight: FontWeight.w600,
                color: kMuted,
              ),
            ),
          );
        }
        return ListTile(
          dense: true,
          contentPadding: const EdgeInsets.symmetric(horizontal: 16),
          leading: SizedBox(
            width: 32,
            child: Text('${index + 1}', style: TextStyle(fontSize: 11, color: kMuted)),
          ),
          title: Text(
            name,
            style: TextStyle(fontSize: 13.5, color: kInk, height: 1.3),
          ),
          trailing: Icon(Icons.chevron_right, size: 18, color: kMuted),
          onTap: () => _openChapter(index),
        );
      },
    );
  }
}

String _textOf(Object? raw, {String fallback = ''}) {
  final String text = raw == null ? '' : '$raw';
  return text.isEmpty ? fallback : text;
}

bool _boolOf(Object? raw) {
  if (raw is bool) return raw;
  if (raw is num) return raw != 0;
  if (raw is String) return raw == 'true' || raw == '1';
  return false;
}

int _countOf(Object? raw) {
  if (raw is num) return raw.toInt();
  if (raw is List) return raw.length;
  return 0;
}

String _formatErrors(Object? raw) {
  if (raw == null) return '';
  if (raw is String) return raw;
  if (raw is List && raw.isNotEmpty) {
    final List<String> parts = raw.map((dynamic item) {
      if (item is Map) {
        final String name = '${item['name'] ?? item['source'] ?? ''}';
        final String message = '${item['error'] ?? item['message'] ?? item}';
        return name.isEmpty ? message : '$name：$message';
      }
      return '$item';
    }).toList();
    return parts.join('；');
  }
  return '';
}
