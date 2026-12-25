import 'package:flutter/material.dart';

import '../api/gateway.dart';
import '../theme/app_theme.dart';
import 'booklist_screen.dart';
import 'catalog_screen.dart';
import 'settings_screen.dart';

/// 主框架：底部三个标签（今日书单 / 线上书库 / 设置）。
///
/// 页面按需创建并保留状态，切换标签不会重复请求。
class HomeShell extends StatefulWidget {
  const HomeShell({super.key, required this.client});

  final BooksGateway client;

  @override
  State<HomeShell> createState() => _HomeShellState();
}

class _HomeShellState extends State<HomeShell> {
  int _index = 0;
  final List<Widget?> _pages = <Widget?>[null, null, null];

  @override
  void initState() {
    super.initState();
    _pages[0] = _buildPage(0);
  }

  Widget _buildPage(int index) {
    if (index == 1) {
      return CatalogScreen(client: widget.client, onSessionLost: () {});
    }
    if (index == 2) {
      return SettingsScreen(client: widget.client, onLoggedOut: () {});
    }
    return BookListScreen(client: widget.client, onSessionLost: () {});
  }

  void _select(int index) {
    setState(() {
      _index = index;
      _pages[index] ??= _buildPage(index);
    });
  }

  @override
  Widget build(BuildContext context) {
    return Scaffold(
      body: IndexedStack(
        index: _index,
        children: List<Widget>.generate(
          3,
          (int index) => _pages[index] ?? const SizedBox.shrink(),
        ),
      ),
      bottomNavigationBar: BottomNavigationBar(
        currentIndex: _index,
        onTap: _select,
        type: BottomNavigationBarType.fixed,
        backgroundColor: kCard,
        selectedItemColor: kPrimary,
        unselectedItemColor: kMuted,
        items: const <BottomNavigationBarItem>[
          BottomNavigationBarItem(
            icon: Icon(Icons.menu_book_outlined),
            activeIcon: Icon(Icons.menu_book),
            label: '今日书单',
          ),
          BottomNavigationBarItem(
            icon: Icon(Icons.local_library_outlined),
            activeIcon: Icon(Icons.local_library),
            label: '线上书库',
          ),
          BottomNavigationBarItem(
            icon: Icon(Icons.settings_outlined),
            activeIcon: Icon(Icons.settings),
            label: '设置',
          ),
        ],
      ),
    );
  }
}
