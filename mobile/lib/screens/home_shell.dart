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
  final GlobalKey<FeedScreenState> _feedKey = GlobalKey<FeedScreenState>();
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
            CatalogScreen(
              client: widget.client,
              bridge: widget.bridge,
              onSessionLost: () {},
            ),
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
      return BookshelfScreen(
        key: _shelfKey,
        bridge: widget.bridge,
        // v3.11 AC1：书架没文件没书源的书「去搜书」→ 切到推荐页并填书名搜索。
        onFindBook: (String title) {
          _select(1);
          WidgetsBinding.instance.addPostFrameCallback((_) {
            _feedKey.currentState?.startSearch(title);
          });
        },
      );
    }
    if (index == 2) {
      return SettingsScreen(
        client: widget.client,
        bridge: widget.bridge,
        onLoggedOut: () {},
        // 登录成功后推荐页自动重拉（第 1 页懒建，未建过则忽略）。
        onLoggedIn: () => _feedKey.currentState?.refresh(),
        onOpenCatalog: _openCatalog,
        onOpenSources: _openSources,
      );
    }
    return FeedScreen(key: _feedKey, bridge: widget.bridge);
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
    // 每次切到推荐页刷新一次剩余额度（搜索页就在推荐页顶部）。
    if (index == 1) {
      _feedKey.currentState?.refreshQuota();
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
      bottomNavigationBar: FloatingTabBar(index: _index, onSelect: _select),
    );
  }
}

/// 酷安式悬浮胶囊底栏：毛玻璃 + 选中项高亮药丸，浮在内容上方。
/// 悬浮胶囊底栏（公开给单测量尺寸）。
class FloatingTabBar extends StatelessWidget {
  const FloatingTabBar({super.key, required this.index, required this.onSelect});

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
        padding: const EdgeInsets.fromLTRB(24, 0, 24, 10),
        child: ClipRRect(
          borderRadius: BorderRadius.circular(33),
          child: BackdropFilter(
            // 毛玻璃：只模糊 App 自身内容（Android 不支持跨窗口模糊，见 README 说明）
            filter: ImageFilter.blur(sigmaX: 18, sigmaY: 18),
            child: Container(
              height: 66,
              decoration: BoxDecoration(
                color: (dark ? const Color(0xFF211E19) : Colors.white)
                    .withValues(alpha: 0.72),
                borderRadius: BorderRadius.circular(33),
                border: Border.all(
                  color: (dark ? Colors.white : Colors.black).withValues(alpha: 0.06),
                ),
              ),
              // 每个 tab 均分整条胶囊：选中高亮占满 1/3，不再是一小块。
              child: Padding(
                padding: const EdgeInsets.symmetric(horizontal: 6, vertical: 6),
                child: Row(
                  children: <Widget>[
                    for (int i = 0; i < _tabs.length; i++)
                      Expanded(child: _item(i, dark)),
                  ],
                ),
              ),
            ),
          ),
        ),
      ),
    );
  }

  Widget _item(int i, bool dark) {
    final bool selected = i == index;
    final (IconData icon, IconData selectedIcon, String label) = _tabs[i];
    // 选中：整格浅底 + 主色图标文字（比原来「小白药丸」大气，也更像酷安）。
    final Color highlight = dark
        ? const Color(0xFF4A2F1D)
        : kPrimary.withValues(alpha: 0.16);
    final Color idle = kInk.withValues(alpha: 0.72);
    return GestureDetector(
      behavior: HitTestBehavior.opaque,
      onTap: () => onSelect(i),
      child: AnimatedContainer(
        duration: const Duration(milliseconds: 180),
        curve: Curves.easeOut,
        decoration: BoxDecoration(
          color: selected ? highlight : Colors.transparent,
          borderRadius: BorderRadius.circular(27),
        ),
        child: Column(
          mainAxisAlignment: MainAxisAlignment.center,
          children: <Widget>[
            Icon(
              selected ? selectedIcon : icon,
              size: 24,
              color: selected ? kPrimary : idle,
            ),
            const SizedBox(height: 3),
            Text(
              label,
              style: TextStyle(
                fontSize: 11,
                fontWeight: selected ? FontWeight.w600 : FontWeight.w400,
                color: selected ? kPrimary : idle,
              ),
            ),
          ],
        ),
      ),
    );
  }
}
