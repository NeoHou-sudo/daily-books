import 'package:flutter/material.dart';

import '../api/gateway.dart';
import '../rust/native_bridge.dart';
import 'bookshelf_screen.dart';
import 'catalog_screen.dart';
import 'feed_screen.dart';
import 'settings_screen.dart';
import 'sources_screen.dart';

/// 主框架：三个一级栏位（推荐图书 / 书架 / 设置）。
///
/// 书库目录与书源管理收进设置页的二级入口；阅读器是全屏页面。
/// 页面首次创建后保留状态，切换栏位不会重复加载。
class HomeShell extends StatefulWidget {
  const HomeShell({super.key, required this.client, this.bridge});

  final BooksGateway client;
  final NativeBridge? bridge;

  @override
  State<HomeShell> createState() => _HomeShellState();
}

class _HomeShellState extends State<HomeShell> {
  static const int _tabCount = 3;

  int _index = 0;
  final GlobalKey<BookshelfScreenState> _shelfKey =
      GlobalKey<BookshelfScreenState>();
  final List<Widget?> _pages = <Widget?>[
    for (int i = 0; i < _tabCount; i++) null,
  ];

  @override
  void initState() {
    super.initState();
    _pages[0] = _buildPage(0);
  }

  void _openCatalog() {
    Navigator.of(context).push(
      MaterialPageRoute<void>(
        builder: (BuildContext context) =>
            CatalogScreen(client: widget.client, onSessionLost: () {}),
      ),
    );
  }

  void _openSources() {
    Navigator.of(context).push(
      MaterialPageRoute<void>(
        builder: (BuildContext context) =>
            SourcesScreen(bridge: widget.bridge),
      ),
    );
  }

  Widget _buildPage(int index) {
    if (index == 1) {
      return BookshelfScreen(key: _shelfKey, bridge: widget.bridge);
    }
    if (index == 2) {
      return SettingsScreen(
        client: widget.client,
        bridge: widget.bridge,
        onLoggedOut: () {},
        onOpenCatalog: _openCatalog,
        onOpenSources: _openSources,
      );
    }
    return FeedScreen(
      bridge: widget.bridge,
      onOpenShelf: () => _select(1),
    );
  }

  void _select(int index) {
    setState(() {
      _index = index;
      _pages[index] ??= _buildPage(index);
    });
    // 书架可能在别的栏位被加过书，切回来时重读一次。
    if (index == 1) {
      _shelfKey.currentState?.refresh();
    }
  }

  @override
  Widget build(BuildContext context) {
    final ThemeData theme = Theme.of(context);
    return Scaffold(
      body: IndexedStack(
        index: _index,
        children: List<Widget>.generate(
          _tabCount,
          (int index) => _pages[index] ?? const SizedBox.shrink(),
        ),
      ),
      bottomNavigationBar: NavigationBar(
        selectedIndex: _index,
        onDestinationSelected: _select,
        backgroundColor: theme.cardColor,
        destinations: const <NavigationDestination>[
          NavigationDestination(
            icon: Icon(Icons.explore_outlined),
            selectedIcon: Icon(Icons.explore),
            label: '推荐图书',
          ),
          NavigationDestination(
            icon: Icon(Icons.menu_book_outlined),
            selectedIcon: Icon(Icons.menu_book),
            label: '书架',
          ),
          NavigationDestination(
            icon: Icon(Icons.tune_outlined),
            selectedIcon: Icon(Icons.tune),
            label: '设置',
          ),
        ],
      ),
    );
  }
}
