import 'package:flutter/material.dart';

import 'dart:ui';

import '../api/gateway.dart';
import '../rust/native_bridge.dart';
import '../theme/app_theme.dart';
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
    // 开源阅读式布局：书架是首页，推荐与「我的」是新增的入口。
    if (index == 0) {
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
      onOpenShelf: () => _select(0),
    );
  }

  void _select(int index) {
    setState(() {
      _index = index;
      _pages[index] ??= _buildPage(index);
    });
    // 书架可能在别的栏位被加过书，切回来时重读一次。
    if (index == 0) {
      _shelfKey.currentState?.refresh();
    }
  }

  @override
  Widget build(BuildContext context) {
    return Scaffold(
      extendBody: true,
      body: IndexedStack(
        index: _index,
        children: List<Widget>.generate(
          _tabCount,
          (int index) => _pages[index] ?? const SizedBox.shrink(),
        ),
      ),
      bottomNavigationBar: _FloatingTabBar(index: _index, onSelect: _select),
    );
  }
}

/// 酷安式悬浮胶囊底栏：毛玻璃 + 选中项高亮药丸，浮在内容上方。
class _FloatingTabBar extends StatelessWidget {
  const _FloatingTabBar({required this.index, required this.onSelect});

  final int index;
  final ValueChanged<int> onSelect;

  static const List<(IconData, IconData, String)> _tabs = <(IconData, IconData, String)>[
    (Icons.menu_book_outlined, Icons.menu_book, '书架'),
    (Icons.explore_outlined, Icons.explore, '推荐'),
    (Icons.person_outline, Icons.person, '我的'),
  ];

  @override
  Widget build(BuildContext context) {
    final bool dark = Theme.of(context).brightness == Brightness.dark;
    return SafeArea(
      top: false,
      child: Padding(
        padding: const EdgeInsets.fromLTRB(36, 0, 36, 10),
        child: ClipRRect(
          borderRadius: BorderRadius.circular(32),
          child: BackdropFilter(
            // 毛玻璃：只模糊 App 自身内容（Android 不支持跨窗口模糊，见 README 说明）
            filter: ImageFilter.blur(sigmaX: 18, sigmaY: 18),
            child: Container(
              height: 62,
              decoration: BoxDecoration(
                color: (dark ? const Color(0xFF211E19) : Colors.white)
                    .withValues(alpha: 0.72),
                borderRadius: BorderRadius.circular(32),
                border: Border.all(
                  color: (dark ? Colors.white : Colors.black).withValues(alpha: 0.06),
                ),
              ),
              child: Row(
                mainAxisAlignment: MainAxisAlignment.spaceEvenly,
                children: <Widget>[
                  for (int i = 0; i < _tabs.length; i++) _item(i),
                ],
              ),
            ),
          ),
        ),
      ),
    );
  }

  Widget _item(int i) {
    final bool selected = i == index;
    final (IconData icon, IconData selectedIcon, String label) = _tabs[i];
    return GestureDetector(
      behavior: HitTestBehavior.opaque,
      onTap: () => onSelect(i),
      child: AnimatedContainer(
        duration: const Duration(milliseconds: 180),
        curve: Curves.easeOut,
        padding: const EdgeInsets.symmetric(horizontal: 14, vertical: 6),
        decoration: BoxDecoration(
          color: selected ? kPrimary : Colors.transparent,
          borderRadius: BorderRadius.circular(20),
        ),
        child: Column(
          mainAxisSize: MainAxisSize.min,
          children: <Widget>[
            Icon(
              selected ? selectedIcon : icon,
              size: 22,
              color: selected ? Colors.white : kInk.withValues(alpha: 0.75),
            ),
            const SizedBox(height: 2),
            Text(
              label,
              style: TextStyle(
                fontSize: 10.5,
                fontWeight: selected ? FontWeight.w600 : FontWeight.w400,
                color: selected ? Colors.white : kInk.withValues(alpha: 0.75),
              ),
            ),
          ],
        ),
      ),
    );
  }
}
