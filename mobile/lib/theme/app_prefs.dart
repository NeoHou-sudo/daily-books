import 'package:flutter/material.dart';
import 'package:shared_preferences/shared_preferences.dart';

import '../config/config_store.dart';

/// 全局外观偏好（主题 / 字体 / 书架与推荐页布局）。
///
/// 数据存在 SharedPreferences，App 启动时加载一次；修改后立即通知界面刷新。
class AppPrefs extends ChangeNotifier {
  AppPrefs._(this._prefs);

  static const String kThemeMode = 'app_theme_mode';
  static const String kFontFamily = 'reader_font_family';
  static const String kFontSize = 'reader_font_size';
  static const String kLineHeight = 'reader_line_height';
  static const String kShelfView = 'shelf_view';
  static const String kFeedLayout = 'feed_layout';

  final SharedPreferences _prefs;

  ThemeMode _themeMode = ThemeMode.system;
  String _fontFamily = '';
  double _fontSize = 17;
  double _lineHeight = 1.8;
  String _shelfView = 'ibooks';
  String _feedLayout = 'waterfall';

  ThemeMode get themeMode => _themeMode;

  /// 空串表示跟随系统默认字体。
  String get fontFamily => _fontFamily;

  double get fontSize => _fontSize;

  double get lineHeight => _lineHeight;

  /// `ibooks` 或 `list`。
  String get shelfView => _shelfView;

  /// `waterfall` 或 `cards`。
  String get feedLayout => _feedLayout;

  bool get followSystem => _themeMode == ThemeMode.system;

  static Future<AppPrefs> load() async {
    final SharedPreferences prefs = await SharedPreferences.getInstance();
    final AppPrefs result = AppPrefs._(prefs);
    final String mode = prefs.getString(kThemeMode) ?? 'system';
    result._themeMode = switch (mode) {
      'light' => ThemeMode.light,
      'dark' => ThemeMode.dark,
      _ => ThemeMode.system,
    };
    result._fontFamily = prefs.getString(kFontFamily) ?? '';
    result._fontSize = (prefs.getDouble(kFontSize) ?? 17).clamp(14, 30);
    result._lineHeight = (prefs.getDouble(kLineHeight) ?? 1.8).clamp(1.4, 2.2);
    result._shelfView = prefs.getString(kShelfView) == 'list' ? 'list' : 'ibooks';
    result._feedLayout =
        prefs.getString(kFeedLayout) == 'cards' ? 'cards' : 'waterfall';
    return result;
  }

  Future<void> setThemeMode(ThemeMode mode) async {
    if (_themeMode == mode) return;
    _themeMode = mode;
    notifyListeners();
    await _prefs.setString(
      kThemeMode,
      switch (mode) {
        ThemeMode.light => 'light',
        ThemeMode.dark => 'dark',
        ThemeMode.system => 'system',
      },
    );
    ConfigStore.schedulePersist();
  }

  Future<void> setFontFamily(String family) async {
    if (_fontFamily == family) return;
    _fontFamily = family;
    notifyListeners();
    await _prefs.setString(kFontFamily, family);
    ConfigStore.schedulePersist();
  }

  Future<void> setFontSize(double value) async {
    final double v = value.clamp(14, 30).toDouble();
    if ((_fontSize - v).abs() < 0.01) return;
    _fontSize = v;
    notifyListeners();
    await _prefs.setDouble(kFontSize, v);
    ConfigStore.schedulePersist();
  }

  Future<void> setLineHeight(double value) async {
    final double v = value.clamp(1.4, 2.2).toDouble();
    if ((_lineHeight - v).abs() < 0.01) return;
    _lineHeight = v;
    notifyListeners();
    await _prefs.setDouble(kLineHeight, v);
    ConfigStore.schedulePersist();
  }

  Future<void> setShelfView(String value) async {
    final String v = value == 'list' ? 'list' : 'ibooks';
    if (_shelfView == v) return;
    _shelfView = v;
    notifyListeners();
    await _prefs.setString(kShelfView, v);
    ConfigStore.schedulePersist();
  }

  Future<void> setFeedLayout(String value) async {
    final String v = value == 'cards' ? 'cards' : 'waterfall';
    if (_feedLayout == v) return;
    _feedLayout = v;
    notifyListeners();
    await _prefs.setString(kFeedLayout, v);
    ConfigStore.schedulePersist();
  }
}

/// 通过 InheritedNotifier 把 [AppPrefs] 提供给任意子页面。
class AppPrefsScope extends InheritedNotifier<AppPrefs> {
  const AppPrefsScope({
    super.key,
    required AppPrefs prefs,
    required super.child,
  }) : super(notifier: prefs);

  static AppPrefs of(BuildContext context) {
    final AppPrefsScope? scope =
        context.dependOnInheritedWidgetOfExactType<AppPrefsScope>();
    assert(scope != null, 'AppPrefsScope 未挂载');
    return scope!.notifier!;
  }

  static AppPrefs? maybeOf(BuildContext context) {
    return context
        .dependOnInheritedWidgetOfExactType<AppPrefsScope>()
        ?.notifier;
  }
}
