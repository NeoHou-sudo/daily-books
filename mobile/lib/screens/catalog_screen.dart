import 'package:flutter/material.dart';
import 'package:flutter/services.dart';

import '../api/api_client.dart';
import '../api/models.dart';
import '../theme/app_theme.dart';
import '../widgets/book_card.dart';
import '../widgets/tag_chip.dart';

/// 线上书库目录：横向标签筛选 + 搜索 + 分页。
class CatalogScreen extends StatefulWidget {
  const CatalogScreen({
    super.key,
    required this.client,
    required this.onSessionLost,
  });

  final ApiClient client;
  final VoidCallback onSessionLost;

  @override
  State<CatalogScreen> createState() => _CatalogScreenState();
}

class _CatalogScreenState extends State<CatalogScreen> {
  static const int _pageSize = 24;
  static const String _allTag = '全部';

  final TextEditingController _searchController = TextEditingController();

  List<TagCount> _tags = const <TagCount>[];
  List<CatalogBook> _books = const <CatalogBook>[];
  String _tag = _allTag;
  String _query = '';
  int _page = 1;
  int _pages = 1;
  int _total = 0;
  bool _loading = true;
  String _error = '';

  @override
  void initState() {
    super.initState();
    _loadTags();
    _loadBooks();
  }

  @override
  void dispose() {
    _searchController.dispose();
    super.dispose();
  }

  Future<void> _loadTags() async {
    try {
      final List<TagCount> tags = await widget.client.catalogTags();
      if (!mounted) return;
      setState(() {
        _tags = tags;
        final bool hasAll =
            tags.any((TagCount item) => item.tag == _allTag);
        if (!hasAll) {
          _tags = <TagCount>[
            TagCount(tag: _allTag, count: _total),
            ...tags,
          ];
        }
      });
    } on ApiException catch (error) {
      if (!mounted) return;
      if (error.unauthorized) {
        widget.onSessionLost();
      }
      // 标签加载失败不阻塞书籍列表，用户仍可搜索。
    }
  }

  Future<void> _loadBooks() async {
    setState(() {
      _loading = true;
      _error = '';
    });
    try {
      final CatalogPage page = await widget.client.catalog(
        tag: _tag,
        query: _query,
        page: _page,
        pageSize: _pageSize,
      );
      if (!mounted) return;
      setState(() {
        _books = page.books;
        _total = page.total;
        _page = page.page < 1 ? 1 : page.page;
        _pages = page.pages < 1 ? 1 : page.pages;
        _loading = false;
      });
    } on ApiException catch (error) {
      if (!mounted) return;
      if (error.unauthorized) {
        widget.onSessionLost();
        return;
      }
      setState(() {
        _error = error.message;
        _loading = false;
      });
    }
  }

  void _selectTag(String tag) {
    if (_tag == tag) return;
    setState(() {
      _tag = tag;
      _page = 1;
    });
    _loadBooks();
  }

  void _submitSearch(String value) {
    final String query = value.trim();
    setState(() {
      _query = query;
      _page = 1;
    });
    _loadBooks();
  }

  void _clearSearch() {
    _searchController.clear();
    if (_query.isEmpty) return;
    _submitSearch('');
  }

  void _goPage(int page) {
    if (page < 1 || page > _pages || page == _page) return;
    setState(() => _page = page);
    _loadBooks();
  }

  Future<void> _showDetail(CatalogBook book) async {
    await showDialog<void>(
      context: context,
      builder: (BuildContext dialogContext) {
        return AlertDialog(
          title: Text(book.title.isEmpty ? '未命名' : book.title),
          content: SingleChildScrollView(
            child: Column(
              mainAxisSize: MainAxisSize.min,
              crossAxisAlignment: CrossAxisAlignment.start,
              children: <Widget>[
                _detailRow('作者', book.author.isEmpty ? '佚名' : book.author),
                if (book.category.isNotEmpty)
                  _detailRow('分类', book.category),
                if (book.year.isNotEmpty) _detailRow('年份', book.year),
                if (book.publisher.isNotEmpty)
                  _detailRow('出版社', book.publisher),
                if (book.language.isNotEmpty)
                  _detailRow('语言', book.language),
                if (book.fileExt.isNotEmpty)
                  _detailRow('格式', book.fileExt.toUpperCase()),
                if (book.filesize.isNotEmpty)
                  _detailRow('大小', book.filesize),
                if (book.rating != null)
                  _detailRow('评分', book.rating!.toStringAsFixed(1)),
                if (book.zlibUrl.isNotEmpty)
                  _detailRow('Z-Library', book.zlibUrl),
              ],
            ),
          ),
          actions: <Widget>[
            TextButton(
              onPressed: () => Navigator.of(dialogContext).pop(),
              child: const Text('关闭'),
            ),
            if (book.zlibUrl.isNotEmpty)
              TextButton(
                onPressed: () async {
                  await Clipboard.setData(
                    ClipboardData(text: book.zlibUrl),
                  );
                  if (!dialogContext.mounted) return;
                  Navigator.of(dialogContext).pop();
                  if (!mounted) return;
                  _showSnack('链接已复制');
                },
                child: const Text('复制链接'),
              ),
          ],
        );
      },
    );
  }

  Widget _detailRow(String label, String value) {
    return Padding(
      padding: const EdgeInsets.only(bottom: 8),
      child: Row(
        crossAxisAlignment: CrossAxisAlignment.start,
        children: <Widget>[
          SizedBox(
            width: 72,
            child: Text(
              label,
              style: const TextStyle(fontSize: 12, color: kMuted),
            ),
          ),
          Expanded(
            child: Text(
              value,
              style: const TextStyle(fontSize: 12, color: kInk, height: 1.4),
            ),
          ),
        ],
      ),
    );
  }

  void _showSnack(String message) {
    if (!mounted) return;
    ScaffoldMessenger.of(context).showSnackBar(
      SnackBar(content: Text(message)),
    );
  }

  @override
  Widget build(BuildContext context) {
    return Scaffold(
      appBar: AppBar(
        title: const Text('线上书库'),
        actions: <Widget>[
          IconButton(
            onPressed: _loading ? null : _loadBooks,
            tooltip: '刷新',
            icon: const Icon(Icons.refresh),
          ),
        ],
      ),
      body: Column(
        children: <Widget>[
          _buildSearchBar(),
          _buildTagBar(),
          _buildCountBar(),
          Expanded(child: _buildContent()),
          _buildPager(),
        ],
      ),
    );
  }

  Widget _buildSearchBar() {
    return Padding(
      padding: const EdgeInsets.fromLTRB(12, 8, 12, 4),
      child: TextField(
        controller: _searchController,
        textInputAction: TextInputAction.search,
        onSubmitted: _submitSearch,
        decoration: InputDecoration(
          hintText: '搜索书名 / 作者',
          prefixIcon: const Icon(Icons.search),
          suffixIcon: IconButton(
            onPressed: _clearSearch,
            tooltip: '清除搜索',
            icon: const Icon(Icons.close, size: 18),
          ),
          border: const OutlineInputBorder(),
          isDense: true,
        ),
      ),
    );
  }

  Widget _buildTagBar() {
    if (_tags.isEmpty) {
      return const SizedBox(height: 8);
    }
    return SizedBox(
      height: 48,
      child: ListView.builder(
        scrollDirection: Axis.horizontal,
        padding: const EdgeInsets.symmetric(horizontal: 12, vertical: 6),
        itemCount: _tags.length,
        itemBuilder: (BuildContext context, int index) {
          final TagCount tag = _tags[index];
          return TagChip(
            label: tag.tag,
            count: tag.count,
            selected: tag.tag == _tag,
            onTap: () => _selectTag(tag.tag),
          );
        },
      ),
    );
  }

  Widget _buildCountBar() {
    return Padding(
      padding: const EdgeInsets.fromLTRB(14, 2, 14, 6),
      child: Row(
        children: <Widget>[
          Text(
            _tag == _allTag ? '共 $_total 本' : '「$_tag」共 $_total 本',
            style: const TextStyle(fontSize: 12, color: kMuted),
          ),
          const Spacer(),
          if (_loading)
            const SizedBox(
              width: 14,
              height: 14,
              child: CircularProgressIndicator(strokeWidth: 2),
            ),
        ],
      ),
    );
  }

  Widget _buildContent() {
    if (_loading && _books.isEmpty) {
      return const Center(
        child: Column(
          mainAxisSize: MainAxisSize.min,
          children: <Widget>[
            CircularProgressIndicator(color: kPrimary),
            SizedBox(height: 12),
            Text('正在读取线上书库…', style: TextStyle(color: kMuted)),
          ],
        ),
      );
    }
    if (_error.isNotEmpty && _books.isEmpty) {
      return ListView(
        padding: const EdgeInsets.all(24),
        children: <Widget>[
          const SizedBox(height: 40),
          const Icon(Icons.cloud_off, size: 48, color: kDanger),
          const SizedBox(height: 12),
          Text(
            _error,
            textAlign: TextAlign.center,
            style: const TextStyle(fontSize: 13, color: kInk, height: 1.6),
          ),
          const SizedBox(height: 16),
          Center(
            child: OutlinedButton.icon(
              onPressed: _loadBooks,
              icon: const Icon(Icons.refresh, size: 18),
              label: const Text('重试'),
            ),
          ),
        ],
      );
    }
    if (_books.isEmpty) {
      return ListView(
        padding: const EdgeInsets.all(24),
        children: const <Widget>[
          SizedBox(height: 60),
          Icon(Icons.local_library_outlined, size: 48, color: kMuted),
          SizedBox(height: 12),
          Center(
            child: Text(
              '没有匹配的书。可以先到后端导入线上书库快照，或换个关键词。',
              textAlign: TextAlign.center,
              style: TextStyle(fontSize: 13, color: kMuted, height: 1.6),
            ),
          ),
        ],
      );
    }
    return RefreshIndicator(
      onRefresh: _loadBooks,
      child: ListView.builder(
        physics: const AlwaysScrollableScrollPhysics(),
        padding: const EdgeInsets.fromLTRB(12, 4, 12, 12),
        itemCount: _books.length,
        itemBuilder: (BuildContext context, int index) {
          final CatalogBook book = _books[index];
          return CatalogCard(
            book: book,
            onTap: () => _showDetail(book),
          );
        },
      ),
    );
  }

  Widget _buildPager() {
    if (_total == 0) return const SizedBox.shrink();
    return Container(
      decoration: const BoxDecoration(
        color: kCard,
        border: Border(top: BorderSide(color: kLine)),
      ),
      child: SafeArea(
        top: false,
        child: Padding(
          padding: const EdgeInsets.symmetric(horizontal: 8, vertical: 2),
          child: Row(
            mainAxisAlignment: MainAxisAlignment.center,
            children: <Widget>[
              IconButton(
                onPressed: _page > 1 && !_loading
                    ? () => _goPage(_page - 1)
                    : null,
                tooltip: '上一页',
                icon: const Icon(Icons.chevron_left),
              ),
              Text(
                '$_page / $_pages',
                style: const TextStyle(fontSize: 13, color: kInk),
              ),
              IconButton(
                onPressed: _page < _pages && !_loading
                    ? () => _goPage(_page + 1)
                    : null,
                tooltip: '下一页',
                icon: const Icon(Icons.chevron_right),
              ),
            ],
          ),
        ),
      ),
    );
  }
}
