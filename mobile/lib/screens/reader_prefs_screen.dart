import 'dart:async';

import 'package:flutter/material.dart';
import 'package:shared_preferences/shared_preferences.dart';

import '../config/config_store.dart';
import '../reader/reader_theme.dart';
import '../rust/native_bridge.dart';
import '../theme/app_prefs.dart';
import '../theme/app_theme.dart';

/// 阅读体验：主题、正文字号、行距、字体、书架样式。
///
/// v3.14：字号 / 行距 / 字体改成直接改阅读器真正读取的那份配置
/// （`reader_font_size_pref` / `reader_line_height_pref` / `reader_font_id`），
/// 同时同步到 App 外观偏好和引擎设置——以前这里只写旧键，阅读器读的是另一套键，
/// 出现「设置页改了、进书没变」。
/// v3.12 AC5 增加「本地书用开源阅读阅读」开关（偏好键 `reader.legado_embed`，
/// 默认开，是本地书替换出问题时的退路）。
class ReaderPrefsPage extends StatefulWidget {
  const ReaderPrefsPage({super.key});

  @override
  State<ReaderPrefsPage> createState() => _ReaderPrefsPageState();
}

class _ReaderPrefsPageState extends State<ReaderPrefsPage> {
  /// `reader.legado_embed` 偏好键（与 `legadoEmbedEnabled()` 同一键）。
  static const String _legadoEmbedKey = 'reader.legado_embed';

  bool _legadoEmbed = true;
  ReaderConfig _cfg = ReaderConfig();
  AppPrefs? _appPrefs;
  bool _loaded = false;

  @override
  void initState() {
    super.initState();
    _load();
  }

  @override
  void didChangeDependencies() {
    super.didChangeDependencies();
    _appPrefs = AppPrefsScope.maybeOf(context);
  }

  Future<void> _load() async {
    try {
      final SharedPreferences prefs = await SharedPreferences.getInstance();
      final ReaderConfig cfg = ReaderConfig.fromPrefs(prefs);
      if (!mounted) return;
      setState(() {
        _cfg = cfg;
        _legadoEmbed = prefs.getBool(_legadoEmbedKey) ?? true;
        _loaded = true;
      });
    } catch (_) {
      if (mounted) setState(() => _loaded = true);
    }
  }

  Future<void> _setLegadoEmbed(bool value) async {
    setState(() => _legadoEmbed = value);
    try {
      final SharedPreferences prefs = await SharedPreferences.getInstance();
      await prefs.setBool(_legadoEmbedKey, value);
      await ConfigStore.instance?.persist();
    } catch (_) {}
  }

  /// 改阅读器配置：写回阅读器键 + 同步 App 外观偏好 + 引擎设置 + 配置文件。
  Future<void> _update(void Function(ReaderConfig cfg) mutate) async {
    mutate(_cfg);
    setState(() {});
    try {
      final SharedPreferences prefs = await SharedPreferences.getInstance();
      await _cfg.persist(prefs);
      final AppPrefs? app = _appPrefs;
      if (app != null) {
        await app.setFontSize(_cfg.fontSize);
        await app.setLineHeight(_cfg.lineHeight);
        await app.setFontFamily(_appFontFamilyOf(_cfg.fontId));
      }
      final NativeBridge? bridge = NativeBridge.instance;
      if (bridge != null && bridge.available) {
        unawaited(bridge.call('settings.update', <String, dynamic>{
          'reader_theme': _cfg.paletteId,
          'reader_font_size': _cfg.fontSize,
          'reader_line_height': _cfg.lineHeight,
        }));
      }
      ConfigStore.schedulePersist();
    } catch (_) {}
  }

  /// 阅读器字体 id → App 全局字体族名（AppPrefs.fontFamily）。
  String _appFontFamilyOf(String fontId) {
    if (fontId == 'serif') return 'Noto Serif CJK SC';
    if (fontId == 'sans') return 'Noto Sans CJK SC';
    if (fontId.startsWith('custom:')) return fontId.substring('custom:'.length);
    return '';
  }

  @override
  Widget build(BuildContext context) {
    return Scaffold(
      appBar: AppBar(title: const Text('阅读体验')),
      body: ListView(
        padding: const EdgeInsets.fromLTRB(12, 8, 12, 28),
        children: <Widget>[
          if (_loaded) _appearanceCard(context),
          _readerCard(context),
        ],
      ),
    );
  }

  /// 「本地书用开源阅读阅读」退路开关（v3.12 AC5 / 待确认 4）。
  Widget _readerCard(BuildContext context) {
    final Color muted = Theme.of(context).colorScheme.onSurfaceVariant;
    return _card('阅读器', <Widget>[
      // SwitchListTile 画背景/墨迹要最近的 Material 祖先；_card 用的是带背景色的
      // DecoratedBox，会盖掉 ListTile 的效果并触发框架断言，这里补一层 Material。
      Material(
        type: MaterialType.transparency,
        child: SwitchListTile(
          contentPadding: EdgeInsets.zero,
          dense: true,
          title: const Text('本地书用开源阅读阅读', style: TextStyle(fontSize: 14)),
          subtitle: Text(
            '关掉后本地书改用自带阅读器（替换功能出问题时可以切回来）',
            style: TextStyle(fontSize: 11, color: muted),
          ),
          value: _legadoEmbed,
          onChanged: _setLegadoEmbed,
        ),
      ),
    ]);
  }

  Widget _appearanceCard(BuildContext context) {
    final AppPrefs prefs = AppPrefsScope.of(context);
    final Color muted = Theme.of(context).colorScheme.onSurfaceVariant;
    final List<ReaderFont> fonts = readerFontList();
    final String currentFont = fonts.any((ReaderFont f) => f.id == _cfg.fontId)
        ? _cfg.fontId
        : 'serif';
    return Padding(
      padding: const EdgeInsets.only(bottom: 12),
      child: _card('外观与字体', <Widget>[
        Text('主题', style: TextStyle(fontSize: 12, color: kMuted)),
        const SizedBox(height: 6),
        SegmentedButton<ThemeMode>(
          segments: const <ButtonSegment<ThemeMode>>[
            ButtonSegment<ThemeMode>(
              value: ThemeMode.system,
              label: Text('跟随系统'),
              icon: Icon(Icons.brightness_auto_outlined, size: 18),
            ),
            ButtonSegment<ThemeMode>(
              value: ThemeMode.light,
              label: Text('浅色'),
              icon: Icon(Icons.light_mode_outlined, size: 18),
            ),
            ButtonSegment<ThemeMode>(
              value: ThemeMode.dark,
              label: Text('深色'),
              icon: Icon(Icons.dark_mode_outlined, size: 18),
            ),
          ],
          selected: <ThemeMode>{prefs.themeMode},
          onSelectionChanged: (Set<ThemeMode> value) {
            prefs.setThemeMode(value.first);
          },
        ),
        const SizedBox(height: 14),
        Row(
          children: <Widget>[
            Text('正文字号', style: TextStyle(fontSize: 12, color: kMuted)),
            Expanded(
              child: Slider(
                value: _cfg.fontSize.clamp(ReaderConfig.minFontSize, ReaderConfig.maxFontSize),
                min: ReaderConfig.minFontSize,
                max: ReaderConfig.maxFontSize,
                divisions: 20,
                label: _cfg.fontSize.round().toString(),
                onChanged: (double v) => _update((ReaderConfig c) => c.fontSize = v.roundToDouble()),
              ),
            ),
            Text('${_cfg.fontSize.round()}',
                style: TextStyle(fontSize: 12, color: kMuted)),
          ],
        ),
        Row(
          children: <Widget>[
            Text('行距', style: TextStyle(fontSize: 12, color: kMuted)),
            Expanded(
              child: Slider(
                value: _cfg.lineHeight.clamp(ReaderConfig.minLineHeight, ReaderConfig.maxLineHeight),
                min: 1.2,
                max: 3.0,
                divisions: 18,
                label: _cfg.lineHeight.toStringAsFixed(1),
                onChanged: (double v) =>
                    _update((ReaderConfig c) => c.lineHeight = (v * 10).round() / 10),
              ),
            ),
            Text(_cfg.lineHeight.toStringAsFixed(1),
                style: TextStyle(fontSize: 12, color: kMuted)),
          ],
        ),
        DropdownButtonFormField<String>(
          key: ValueKey<String>('reader_font_$currentFont'),
          initialValue: currentFont,
          decoration: const InputDecoration(
            labelText: '字体',
            isDense: true,
            border: OutlineInputBorder(),
          ),
          items: <DropdownMenuItem<String>>[
            for (final ReaderFont f in fonts)
              DropdownMenuItem<String>(value: f.id, child: Text(f.label)),
          ],
          onChanged: (String? value) {
            if (value != null) {
              _update((ReaderConfig c) => c.fontId = value);
            }
          },
        ),
        const SizedBox(height: 12),
        Row(
          children: <Widget>[
            Expanded(
              child: SegmentedButton<String>(
                segments: const <ButtonSegment<String>>[
                  ButtonSegment<String>(
                      value: 'ibooks',
                      label: Text('仿真书架'),
                      icon: Icon(Icons.view_module_outlined, size: 18)),
                  ButtonSegment<String>(
                      value: 'list',
                      label: Text('列表'),
                      icon: Icon(Icons.view_list_outlined, size: 18)),
                ],
                selected: <String>{prefs.shelfView},
                onSelectionChanged: (Set<String> value) {
                  prefs.setShelfView(value.first);
                },
              ),
            ),
          ],
        ),
        const SizedBox(height: 8),
        Text(
          '字号、行距与字体同时用于阅读器和书单正文，并会同步进开源阅读和配置文件；深色主题跟随系统时会随系统设置切换。',
          style: TextStyle(fontSize: 11, color: muted, height: 1.5),
        ),
      ]),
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
}
