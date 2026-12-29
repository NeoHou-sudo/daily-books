import 'package:flutter/material.dart';
import 'package:shared_preferences/shared_preferences.dart';

import '../theme/app_prefs.dart';
import '../theme/app_theme.dart';

/// 阅读体验：主题、正文字号、行距、字体、书架样式。
///
/// 内容从原设置页平铺区原样搬来，行为不变（改的是 [AppPrefs]，App 级生效）。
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

  @override
  void initState() {
    super.initState();
    _loadLegadoEmbed();
  }

  Future<void> _loadLegadoEmbed() async {
    try {
      final SharedPreferences prefs = await SharedPreferences.getInstance();
      if (!mounted) return;
      setState(() => _legadoEmbed = prefs.getBool(_legadoEmbedKey) ?? true);
    } catch (_) {}
  }

  Future<void> _setLegadoEmbed(bool value) async {
    setState(() => _legadoEmbed = value);
    try {
      final SharedPreferences prefs = await SharedPreferences.getInstance();
      await prefs.setBool(_legadoEmbedKey, value);
    } catch (_) {}
  }

  @override
  Widget build(BuildContext context) {
    return Scaffold(
      appBar: AppBar(title: const Text('阅读体验')),
      body: ListView(
        padding: const EdgeInsets.fromLTRB(12, 8, 12, 28),
        children: <Widget>[
          _appearanceCard(context),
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
                value: prefs.fontSize,
                min: 14,
                max: 30,
                divisions: 16,
                label: prefs.fontSize.round().toString(),
                onChanged: prefs.setFontSize,
              ),
            ),
            Text('${prefs.fontSize.round()}',
                style: TextStyle(fontSize: 12, color: kMuted)),
          ],
        ),
        Row(
          children: <Widget>[
            Text('行距', style: TextStyle(fontSize: 12, color: kMuted)),
            Expanded(
              child: Slider(
                value: prefs.lineHeight,
                min: 1.4,
                max: 2.2,
                divisions: 8,
                label: prefs.lineHeight.toStringAsFixed(1),
                onChanged: prefs.setLineHeight,
              ),
            ),
            Text(prefs.lineHeight.toStringAsFixed(1),
                style: TextStyle(fontSize: 12, color: kMuted)),
          ],
        ),
        DropdownButtonFormField<String>(
          initialValue: prefs.fontFamily,
          decoration: const InputDecoration(
            labelText: '字体',
            isDense: true,
            border: OutlineInputBorder(),
          ),
          items: const <DropdownMenuItem<String>>[
            DropdownMenuItem<String>(value: '', child: Text('系统默认')),
            DropdownMenuItem<String>(
                value: 'Noto Serif CJK SC', child: Text('宋体（衬线）')),
            DropdownMenuItem<String>(
                value: 'Noto Sans CJK SC', child: Text('黑体（无衬线）')),
          ],
          onChanged: (String? value) {
            if (value != null) prefs.setFontFamily(value);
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
          '字号、行距与字体同时用于阅读器和书单正文；深色主题跟随系统时会随系统设置切换。',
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