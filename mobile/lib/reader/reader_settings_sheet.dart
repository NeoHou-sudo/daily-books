/// 开源阅读风格的阅读设置底部弹层。
///
/// 覆盖：字号滑杆、字重、行距、段距、页边距（上下左右）、对齐、首行缩进、背景色（预置 + 自定义）、
/// 文字颜色、亮度（系统 / 遮罩）、翻页方式（含折角仿真）、动画时长、自动阅读速度、
/// 点击区域、九宫格点击区域、页眉 / 页脚三栏内容、屏幕方向、状态栏与全屏、音量键翻页。
/// 所有项改动后立即回写 [ReaderConfig] 并持久化。
library;

import 'dart:convert';
import 'dart:io';
import 'dart:typed_data';

import 'package:file_selector/file_selector.dart';
import 'package:flutter/material.dart';
import 'package:flutter/services.dart' show FontLoader;
import 'package:path_provider/path_provider.dart';
import 'package:shared_preferences/shared_preferences.dart';

import '../config/config_store.dart';
import 'reader_theme.dart';
import 'legado_channel.dart';

class ReaderSettingsSheetResult {
  const ReaderSettingsSheetResult({required this.config});
  final ReaderConfig config;
}

/// 打开设置弹层；返回 `null` 表示用户取消（未改动）。
Future<ReaderConfig?> showReaderSettingsSheet(
  BuildContext context, {
  required ReaderConfig config,
  required ReaderPalette palette,
  String bookFormat = '',
  void Function()? onFontImported,
}) {
  return showModalBottomSheet<ReaderConfig>(
    context: context,
    isScrollControlled: true,
    backgroundColor: palette.panel,
    shape: const RoundedRectangleBorder(
      borderRadius: BorderRadius.vertical(top: Radius.circular(16)),
    ),
    builder: (BuildContext ctx) => _ReaderSettingsSheet(
      config: config,
      palette: palette,
      bookFormat: bookFormat,
      onFontImported: onFontImported,
    ),
  );
}

class _ReaderSettingsSheet extends StatefulWidget {
  const _ReaderSettingsSheet({
    required this.config,
    required this.palette,
    this.bookFormat = '',
    this.onFontImported,
  });

  final ReaderConfig config;
  final ReaderPalette palette;

  /// 当前阅读的书籍格式（`epub` / `pdf` / `txt` / `online`），
  /// 用来决定「翻页方式」里哪几项可选。
  final String bookFormat;

  /// 导入新字体成功后回调（阅读器重建自绘正文，让新字体生效）。
  final void Function()? onFontImported;

  @override
  State<_ReaderSettingsSheet> createState() => _ReaderSettingsSheetState();
}

class _ReaderSettingsSheetState extends State<_ReaderSettingsSheet> {
  late final ReaderConfig _c = widget.config;
  late final void Function()? _onFontImported = _importFontNotify;

  /// 导入字体成功后回调（阅读器重建自绘正文，让新字体生效）。
  void _importFontNotify() => widget.onFontImported?.call();

  ReaderPalette get _palette => widget.palette;
  Color get _ink => _palette.foreground;
  Color get _muted => _palette.muted;
  Color get _line => _palette.border;
  Color get _surface => _palette.background;

  @override
  Widget build(BuildContext context) {
    final double bottom = MediaQuery.of(context).padding.bottom;
    return DraggableScrollableSheet(
      initialChildSize: 0.62,
      minChildSize: 0.35,
      maxChildSize: 0.92,
      expand: false,
      builder: (BuildContext ctx, ScrollController scrollController) {
        return SingleChildScrollView(
          controller: scrollController,
          padding: EdgeInsets.fromLTRB(16, 10, 16, 16 + bottom),
          child: Column(
            crossAxisAlignment: CrossAxisAlignment.start,
            children: <Widget>[
              Center(
                child: Container(
                  width: 38,
                  height: 4,
                  margin: const EdgeInsets.only(bottom: 6),
                  decoration: BoxDecoration(
                    color: _line,
                    borderRadius: BorderRadius.circular(2),
                  ),
                ),
              ),
              _header(),
              const SizedBox(height: 14),
              _card('字号与排版', <Widget>[
                _slider('字号', _c.fontSize, 12, 32, 1, (double v) {
                  _c.fontSize = v;
                  setState(() {});
                }),
                _slider('行距', _c.lineHeight, 1.2, 3.0, 0.1, (double v) {
                  _c.lineHeight = v;
                  setState(() {});
                }),
                _slider('段距', _c.paragraphSpacing, 0, 40, 2, (double v) {
                  _c.paragraphSpacing = v;
                  setState(() {});
                }),
                const SizedBox(height: 6),
                _segment('字重', <ReaderFontWeight, Widget>{
                  ReaderFontWeight.normal: const Text('正常'),
                  ReaderFontWeight.bold: const Text('粗体'),
                  ReaderFontWeight.light: const Text('细体'),
                }, _c.fontWeight, (ReaderFontWeight v) {
                  _c.fontWeight = v;
                  setState(() {});
                }),
              ]),
              _card('页边距', <Widget>[
                _twoSliders('上', _c.marginTop, '下', _c.marginBottom, (double top, double bottom) {
                  _c.marginTop = top;
                  _c.marginBottom = bottom;
                  setState(() {});
                }),
                _twoSliders('左', _c.marginLeft, '右', _c.marginRight, (double left, double right) {
                  _c.marginLeft = left;
                  _c.marginRight = right;
                  setState(() {});
                }),
              ]),
              _card('对齐与缩进', <Widget>[
                _segment('对齐', <ReaderAlign, Widget>{
                  ReaderAlign.left: const Text('左对齐'),
                  ReaderAlign.justify: const Text('两端'),
                }, _c.alignment, (ReaderAlign v) {
                  _c.alignment = v;
                  setState(() {});
                }),
                _segment('首行缩进', <int, Widget>{
                  0: const Text('无'),
                  2: const Text('2 字'),
                  4: const Text('4 字'),
                }, _c.firstLineIndent, (int v) {
                  _c.firstLineIndent = v;
                  setState(() {});
                }),
              ]),
              _card('背景与文字', <Widget>[
                _paletteRow(),
                const SizedBox(height: 10),
                _fontRow(),
                const SizedBox(height: 10),
                _textColorRow(),
              ]),
              _card('显示', <Widget>[
                _brightnessRow(),
                const SizedBox(height: 12),
                _pageTurnSegment(),
                const SizedBox(height: 8),
                _slider('动画时长（毫秒）', _c.pageAnimSpeed, 150, 600, 10,
                    (double v) {
                  _c.pageAnimSpeed = v;
                  setState(() {});
                }),
                const SizedBox(height: 12),
                _segment('点击区域', <ReaderTapMode, Widget>{
                  ReaderTapMode.page: const Text('左右翻页'),
                  ReaderTapMode.scroll: const Text('上下翻页'),
                }, _c.tapMode, (ReaderTapMode v) {
                  _c.tapMode = v;
                  setState(() {});
                }),
                const SizedBox(height: 12),
                _segment('屏幕方向', <ReaderOrientation, Widget>{
                  ReaderOrientation.portrait: const Text('竖屏'),
                  ReaderOrientation.landscape: const Text('横屏'),
                  ReaderOrientation.auto: const Text('跟随'),
                }, _c.orientation, (ReaderOrientation v) {
                  _c.orientation = v;
                  setState(() {});
                }),
              ]),
              _card('阅读辅助', <Widget>[
                _slider('自动阅读速度（页/分）', _c.autoSpeed, 0.5, 60, 0.5, (double v) {
                  _c.autoSpeed = v;
                  setState(() {});
                }),
                const SizedBox(height: 6),
                _switchRow('隐藏状态栏与导航栏（沉浸）', _c.immersive, (bool v) {
                  _c.immersive = v;
                  setState(() {});
                }),
                _switchRow('音量键翻页', _c.volumeKey, (bool v) {
                  _c.volumeKey = v;
                  setState(() {});
                }),
              ]),
              _card('页眉', <Widget>[_headerRow('页眉', _c.header)]),
              _card('页脚', <Widget>[_headerRow('页脚', _c.footer)]),
              _card('九宫格点击区域', <Widget>[
                _clickGridEditor(_c.clickActions, (ReaderClickActions a) {
                  _c.clickActions = a;
                  setState(() {});
                }),
                const SizedBox(height: 6),
                Text(
                  '点格子弹出可选动作。左列默认上一页、右列下一页、中中格菜单；'
                  '九格里必须保留一格菜单，否则会强制把中中格恢复成菜单。',
                  style: TextStyle(fontSize: 11, color: _muted, height: 1.4),
                ),
              ]),
              const SizedBox(height: 14),
              _saveButton(),
              const SizedBox(height: 12),
            ],
          ),
        );
      },
    );
  }

  Widget _header() {
    return Row(
      children: <Widget>[
        Text('阅读设置',
            style: TextStyle(fontSize: 17, fontWeight: FontWeight.w700, color: _ink)),
        const Spacer(),
        TextButton(
          onPressed: () => Navigator.of(context).pop(),
          child: Text('取消', style: TextStyle(color: _muted, fontSize: 13)),
        ),
      ],
    );
  }

  Widget _saveButton() {
    return SizedBox(
      width: double.infinity,
      height: 44,
      child: FilledButton(
        onPressed: () => Navigator.of(context).pop(_c),
        style: FilledButton.styleFrom(backgroundColor: _ink, foregroundColor: _surface),
        child: const Text('保存'),
      ),
    );
  }

  Widget _card(String title, List<Widget> children) {
    return Container(
      margin: const EdgeInsets.only(bottom: 14),
      padding: const EdgeInsets.fromLTRB(14, 12, 14, 12),
      decoration: BoxDecoration(
        color: _surface,
        borderRadius: BorderRadius.circular(14),
        border: Border.all(color: _line),
      ),
      child: Column(
        crossAxisAlignment: CrossAxisAlignment.start,
        children: <Widget>[
          Text(title,
              style: TextStyle(fontSize: 12, color: _muted, letterSpacing: 1, height: 1.2)),
          const SizedBox(height: 10),
          ...children,
        ],
      ),
    );
  }

  Widget _slider(
    String label,
    double value,
    double min,
    double max,
    double step,
    void Function(double) onChanged,
  ) {
    final int divisions = ((max - min) / step).round().clamp(1, 100);
    final double display = step >= 1 ? value.roundToDouble() : value;
    return Column(
      children: <Widget>[
        Row(
          children: <Widget>[
            Text(label, style: TextStyle(fontSize: 13, color: _ink)),
            const Spacer(),
            Text(
              step >= 1 ? display.round().toString() : display.toStringAsFixed(1),
              style: TextStyle(fontSize: 12, color: _muted),
            ),
          ],
        ),
        Slider(
          value: value.clamp(min, max),
          min: min,
          max: max,
          divisions: divisions,
          onChanged: onChanged,
        ),
      ],
    );
  }

  Widget _twoSliders(
    String leftLabel,
    double left,
    String rightLabel,
    double right,
    void Function(double, double) onChanged,
  ) {
    return Column(
      children: <Widget>[
        Row(
          children: <Widget>[
            Text('$leftLabel ${left.round()}', style: TextStyle(fontSize: 13, color: _ink)),
            const Spacer(),
            Text('$rightLabel ${right.round()}', style: TextStyle(fontSize: 13, color: _ink)),
          ],
        ),
        Slider(
          value: left.clamp(0, 100),
          min: 0,
          max: 100,
          divisions: 20,
          onChanged: (double v) => onChanged(v, right),
        ),
        Slider(
          value: right.clamp(0, 100),
          min: 0,
          max: 100,
          divisions: 20,
          onChanged: (double v) => onChanged(left, v),
        ),
      ],
    );
  }

  Widget _segment<V>(
      String label,
      Map<V, Widget> entries,
      V value,
      void Function(V) onChanged, [
      Set<V>? disabled,
    ]) {
    final Set<V> off = disabled ?? <V>{};
    final List<MapEntry<V, Widget>> list = entries.entries.toList(growable: false);
    return Column(
      children: <Widget>[
        Text(label, style: TextStyle(fontSize: 13, color: _ink)),
        const SizedBox(height: 6),
        Row(
          children: <Widget>[
            for (int i = 0; i < list.length; i++)
              Expanded(
                child: GestureDetector(
                  onTap: off.contains(list[i].key) ? null : () => onChanged(list[i].key),
                  child: Padding(
                    padding: EdgeInsets.only(right: i == list.length - 1 ? 0 : 8),
                    child: _chip(
                      list[i].key == value,
                      list[i].value,
                      disabled: off.contains(list[i].key),
                    ),
                  ),
                ),
              ),
          ],
        ),
      ],
    );
  }

  /// 单个分段按钮；[disabled] 为真时置灰、不可点。
  Widget _chip(bool selected, Widget label, {bool disabled = false}) {
    final Color fg = disabled
        ? _muted.withOpacity(0.55)
        : (selected ? _surface : _ink);
    return Opacity(
      opacity: disabled ? 0.5 : 1.0,
      child: Container(
        height: 34,
        alignment: Alignment.center,
        decoration: BoxDecoration(
          color: selected ? _ink : _surface,
          borderRadius: BorderRadius.circular(9),
          border: Border.all(color: selected ? _ink : _line),
        ),
        child: DefaultTextStyle(
          style: TextStyle(fontSize: 12.5, color: fg),
          child: label,
        ),
      ),
    );
  }

  /// 翻页方式：TXT 与在线书六种全可选；EPUB / PDF 除「上下滚动」外都能选
  /// （覆盖 / 滑动 / 仿真 / 无动画 / 淡入淡出），上下滚动置灰并给一行说明。
  Widget _pageTurnSegment() {
    final bool webBook = widget.bookFormat == 'epub' || widget.bookFormat == 'pdf';
    final Set<ReaderPageTurn> disabled = webBook
        ? <ReaderPageTurn>{ReaderPageTurn.scroll}
        : const <ReaderPageTurn>{};
    return Column(
      crossAxisAlignment: CrossAxisAlignment.start,
      children: <Widget>[
        _segment('翻页方式', <ReaderPageTurn, Widget>{
          ReaderPageTurn.cover: const Text('覆盖'),
          ReaderPageTurn.swipe: const Text('滑动'),
          ReaderPageTurn.simulation: const Text('仿真'),
          ReaderPageTurn.none: const Text('无动画'),
          ReaderPageTurn.scroll: const Text('上下滚动'),
          ReaderPageTurn.fade: const Text('淡入淡出'),
        }, _c.pageTurn, (ReaderPageTurn v) {
          if (disabled.contains(v)) return;
          _c.pageTurn = v;
          setState(() {});
        }, disabled),
        if (webBook)
          Padding(
            padding: const EdgeInsets.only(top: 6),
            child: Text(
              'EPUB / PDF 支持覆盖、滑动、仿真、无动画、淡入淡出；上下滚动暂不支持。',
              style: TextStyle(fontSize: 11, color: _muted, height: 1.4),
            ),
          ),
      ],
    );
  }

  Widget _paletteRow() {
    final List<Widget> swatches = <Widget>[];
    // 第一项「跟随系统」：手机深色主题用夜间黑，浅色主题用米黄。
    swatches.add(Padding(
      padding: const EdgeInsets.only(right: 8),
      child: GestureDetector(
        onTap: () {
          _c.followSystem = true;
          setState(() {});
        },
        child: Container(
          height: 34,
          padding: const EdgeInsets.symmetric(horizontal: 10),
          alignment: Alignment.center,
          decoration: BoxDecoration(
            color: _c.followSystem ? _ink : _surface,
            borderRadius: BorderRadius.circular(10),
            border: Border.all(
              color: _c.followSystem ? _ink : _line,
              width: _c.followSystem ? 2 : 1,
            ),
          ),
          child: Text(
            '跟随系统',
            style: TextStyle(fontSize: 12, color: _c.followSystem ? _surface : _ink),
          ),
        ),
      ),
    ));
    for (final ReaderPalette palette in readerPalettes) {
      final bool selected =
          !_c.followSystem && palette.id == _c.paletteId && _c.customBg.isEmpty;
      swatches.add(Padding(
        padding: const EdgeInsets.only(right: 8),
        child: GestureDetector(
          onTap: () {
            _c.followSystem = false;
            _c.customBg = '';
            _c.customFg = '';
            _c.paletteId = palette.id;
            setState(() {});
          },
          child: Container(
            width: 34,
            height: 34,
            decoration: BoxDecoration(
              color: palette.background,
              borderRadius: BorderRadius.circular(10),
              border: Border.all(
                color: selected ? _ink : _line,
                width: selected ? 2 : 1,
              ),
            ),
            child: Center(
              child: Container(
                width: 14,
                height: 14,
                decoration: BoxDecoration(
                  color: palette.foreground.withOpacity(0.25),
                  borderRadius: BorderRadius.circular(4),
                ),
              ),
            ),
          ),
        ),
      ));
    }
    swatches.add(GestureDetector(
      onTap: () {
        _c.followSystem = false;
        _c.customBg = _hexOf(_palette.background);
        setState(() {});
      },
      child: Container(
        width: 34,
        height: 34,
        decoration: BoxDecoration(
          gradient: const LinearGradient(
            colors: <Color>[Color(0xFF8E6AB0), Color(0xFFE2A93B)],
          ),
          borderRadius: BorderRadius.circular(10),
          border: Border.all(
            color: _c.customBg.isNotEmpty ? _ink : _line,
            width: _c.customBg.isNotEmpty ? 2 : 1,
          ),
        ),
      ),
    ));
    return Column(
      children: <Widget>[
        Text('背景色', style: TextStyle(fontSize: 13, color: _ink)),
        const SizedBox(height: 8),
        Wrap(spacing: 8, runSpacing: 8, children: swatches),
      ],
    );
  }

  Widget _fontRow() {
    final List<ReaderFont> fonts = readerFontList();
    return Column(
      children: <Widget>[
        Text('字体', style: TextStyle(fontSize: 13, color: _ink)),
        const SizedBox(height: 6),
        Wrap(
          spacing: 8,
          runSpacing: 8,
          children: <Widget>[
            for (final ReaderFont font in fonts)
              Padding(
                padding: const EdgeInsets.only(right: 8),
                child: _chip(_c.fontId == font.id, Text(font.label)),
              ),
            GestureDetector(
              onTap: _importing ? null : _importFont,
              child: _chip(
                false,
                Text(_importing ? '正在导入…' : '＋ 导入字体'),
              ),
            ),
          ],
        ),
        const SizedBox(height: 6),
        Text(
          '导入的字体只作用于 TXT 与在线章节；EPUB / PDF 由网页渲染，暂不套用自定义字体。',
          style: TextStyle(fontSize: 11, color: _muted, height: 1.4),
        ),
      ],
    );
  }

  bool _importing = false;

  /// 从本机挑一个 .ttf / .otf 文件导入为阅读字体。
  Future<void> _importFont() async {
    if (_importing) return;
    setState(() => _importing = true);
    try {
      final String? result = await importReadingFont();
      if (result != null && mounted) {
        _c.fontId = 'custom:$result';
        _onFontImported?.call();
        setState(() {});
        if (mounted) {
          ScaffoldMessenger.of(context).showSnackBar(
            SnackBar(content: Text('已导入字体「（已导入）$result」')),
          );
        }
      }
    } finally {
      if (mounted) setState(() => _importing = false);
    }
  }

  Widget _textColorRow() {
    final List<Widget> swatches = <Widget>[];
    final List<Color> presets = <Color>[
      const Color(0xFF1F1F1F),
      const Color(0xFF25322A),
      const Color(0xFF4A3B2A),
      const Color(0xFF1D4ED8),
      const Color(0xFFB3261E),
      const Color(0xFF3F7A46),
    ];
    for (final Color color in presets) {
      final String hex = _hexOf(color);
      final bool selected = _c.customFg.toLowerCase() == hex.toLowerCase();
      swatches.add(GestureDetector(
        onTap: () {
          _c.customFg = selected ? '' : hex;
          setState(() {});
        },
        child: Container(
          width: 30,
          height: 30,
          decoration: BoxDecoration(
            color: color,
            borderRadius: BorderRadius.circular(9),
            border: Border.all(color: selected ? _ink : _line, width: selected ? 2 : 1),
          ),
        ),
      ));
    }
    swatches.add(GestureDetector(
      onTap: () {
        _c.customFg = '';
        setState(() {});
      },
      child: Container(
        width: 30,
        height: 30,
        decoration: BoxDecoration(
          color: _palette.foreground.withOpacity(0.2),
          borderRadius: BorderRadius.circular(9),
          border: Border.all(color: _c.customFg.isEmpty ? _ink : _line, width: 2),
        ),
      ),
    ));
    return Column(
      children: <Widget>[
        Text('文字颜色', style: TextStyle(fontSize: 13, color: _ink)),
        const SizedBox(height: 8),
        Wrap(spacing: 8, runSpacing: 8, children: swatches),
      ],
    );
  }

  Widget _brightnessRow() {
    return Column(
      children: <Widget>[
        Row(
          children: <Widget>[
            Text('亮度', style: TextStyle(fontSize: 13, color: _ink)),
            const Spacer(),
            Text(
              _c.lightMode == ReaderLightMode.overlay
                  ? '遮罩 ${(1 - _c.brightness).toStringAsFixed(2)}'
                  : '跟随系统',
              style: TextStyle(fontSize: 12, color: _muted),
            ),
          ],
        ),
        Row(
          children: <Widget>[
            Expanded(
              child: _chip(
                _c.lightMode == ReaderLightMode.system,
                const Text('系统亮度'),
              ),
            ),
            const SizedBox(width: 8),
            Expanded(
              child: _chip(
                _c.lightMode == ReaderLightMode.overlay,
                const Text('阅读亮度'),
              ),
            ),
          ],
        ),
        if (_c.lightMode == ReaderLightMode.overlay)
          Slider(
            value: (1 - _c.brightness).clamp(0, 1),
            min: 0,
            max: 1,
            divisions: 10,
            onChanged: (double v) {
              _c.brightness = 1 - v;
              setState(() {});
            },
          ),
      ],
    );
  }

  Widget _switchRow(String label, bool value, void Function(bool) onChanged) {
    return Row(
      children: <Widget>[
        Expanded(child: Text(label, style: TextStyle(fontSize: 13, color: _ink))),
        Switch(value: value, onChanged: onChanged),
      ],
    );
  }

  /// 页眉 / 页脚的一行编辑：整体开关 + 左 / 中 / 右三栏各自选内容。
  Widget _headerRow(String label, ReaderHeaderConfig config) {
    return Column(
      children: <Widget>[
        Row(
          children: <Widget>[
            Text('$label（左 / 中 / 右）', style: TextStyle(fontSize: 13, color: _ink)),
            const Spacer(),
            Text(config.visible ? '显示' : '不显示', style: TextStyle(fontSize: 12, color: _muted)),
            const SizedBox(width: 8),
            Switch(value: config.enabled, onChanged: (bool v) {
              _headerPatch(label, config.copyWith(enabled: v));
            }),
          ],
        ),
        Row(
          children: <Widget>[
            for (int i = 0; i < 3; i++)
              Expanded(
                child: _headerFieldPicker(label, i, config, (ReaderHeaderField f) {
                  _headerPatch(label, config.copyWith(
                    left: i == 0 ? f : config.left,
                    middle: i == 1 ? f : config.middle,
                    right: i == 2 ? f : config.right,
                  ));
                }),
              ),
          ],
        ),
        if (!config.enabled)
          Text('已整体关闭，页眉页脚不显示。', style: TextStyle(fontSize: 11, color: _muted)),
      ],
    );
  }

  Widget _headerFieldPicker(
      String label, int slot, ReaderHeaderConfig config, void Function(ReaderHeaderField) onPick) {
    final ReaderHeaderField current =
        slot == 0 ? config.left : (slot == 1 ? config.middle : config.right);
    final String slotName = slot == 0 ? '左' : (slot == 1 ? '中' : '右');
    return PopupMenuButton<String>(
      tooltip: '$label $slotName栏：${current.label}',
      itemBuilder: (BuildContext ctx) => <PopupMenuEntry<String>>[
        for (final ReaderHeaderField field in ReaderHeaderField.values)
          PopupMenuItem<String>(value: field.id, child: Text(field.label)),
      ],
      onSelected: (String id) => onPick(ReaderHeaderField.byId(id)),
      child: _chip(current != ReaderHeaderField.none, Text('$slotName：${current.label}')),
    );
  }

  void _headerPatch(String label, ReaderHeaderConfig value) {
    if (label == '页眉') {
      _c.header = value;
    } else {
      _c.footer = value;
    }
    setState(() {});
  }

  /// 九宫格编辑：3×3 格子，点一格弹动作列表；没菜单格时强制恢复中中格。
  Widget _clickGridEditor(ReaderClickActions actions, void Function(ReaderClickActions) onChanged) {
    return SizedBox(
      height: 108,
      child: GridView.count(
        crossAxisCount: 3,
        mainAxisSpacing: 4,
        crossAxisSpacing: 4,
        shrinkWrap: true,
        children: <Widget>[
          for (int i = 0; i < ReaderClickActions.cellCount; i++)
            Builder(
              builder: (BuildContext ctx) {
                final ReaderClickAction current = actions.cellAt(i);
                final List<PopupMenuEntry<String>> items = <PopupMenuEntry<String>>[
                  for (final ReaderClickAction action in ReaderClickAction.values)
                    PopupMenuItem<String>(
                      value: action.id,
                      child: Row(
                        children: <Widget>[
                          Text(action.label),
                          if (action == current) const Icon(Icons.check, size: 16),
                        ],
                      ),
                    ),
                ];
                return PopupMenuButton<String>(
                  tooltip: current.label,
                  padding: EdgeInsets.zero,
                  child: Container(
                    alignment: Alignment.center,
                    decoration: BoxDecoration(
                      color: current == ReaderClickAction.menu ? _ink : _surface,
                      borderRadius: BorderRadius.circular(8),
                      border: Border.all(
                        color: current == ReaderClickAction.menu ? _ink : _line,
                      ),
                    ),
                    child: Text(
                      current.label,
                      textAlign: TextAlign.center,
                      style: TextStyle(
                        fontSize: 11,
                        color: current == ReaderClickAction.menu ? _surface : _ink,
                      ),
                    ),
                  ),
                  itemBuilder: (BuildContext c) => items,
                  onSelected: (String id) {
                    final List<ReaderClickAction> cells = <ReaderClickAction>[
                      for (int j = 0; j < ReaderClickActions.cellCount; j++)
                        actions.cellAt(j),
                    ];
                    cells[i] = ReaderClickAction.byId(id);
                    onChanged(ReaderClickActions.ensureMenuCell(
                      ReaderClickActions(cells),
                    ));
                  },
                );
              },
            ),
        ],
      ),
    );
  }

  String _hexOf(Color color) {
    final int value = color.value & 0xFFFFFF;
    return '#${value.toRadixString(16).padLeft(6, '0')}';
  }
}

/// 把「#RRGGBB」解析成 [Color]；非法输入返回 `null`。
Color? parseHexColor(String? raw) {
  final String value = (raw ?? '').trim().replaceAll('#', '');
  if (value.length == 6) {
    final int? parsed = int.tryParse(value, radix: 16);
    if (parsed != null) return Color(0xFF000000 | parsed);
  }
  return null;
}

/// 选一个本机字体文件并注册成阅读字体；返回字体家族名，取消 / 失败返回 `null`。
///
/// 家族名用文件名去扩展名（`FontLoader` 注册时用的同一个名）。
/// 导入记录写到 `SharedPreferences` 的 [customFontsKey]，下次启动时由
/// [loadSavedCustomFonts] 重新加载。
Future<String?> importReadingFont() async {
  try {
    final XFile? file = await openFile(
      acceptedTypeGroups: <XTypeGroup>[
        const XTypeGroup(label: '字体文件', extensions: <String>['ttf', 'otf']),
      ],
    );
    if (file == null) return null;
    final String name = _fontFamilyName(file.name);
    if (name.isEmpty) return null;

    final Directory support = await getApplicationSupportDirectory();
    final Directory fontsDir = Directory('${support.path}/fonts');
    if (!await fontsDir.exists()) await fontsDir.create(recursive: true);
    final String targetPath = '${fontsDir.path}/$name.ttf';
    final File target = File(targetPath);
    if (!await target.exists()) {
      await file.saveTo(targetPath);
    }
    final Uint8List data = await target.readAsBytes();
    // 先读一遍字节再注册：文件坏掉时这里会抛异常，界面上表现为「导入失败」。
    await _loadFontFamily(name, data);
    registerCustomFont(name, path: targetPath);
    await _persistCustomFonts();
    return name;
  } catch (_) {
    return null;
  }
}

/// 把一个字体文件字节注册成家族 [family]。
Future<void> _loadFontFamily(String family, Uint8List bytes) async {
  final ByteData byteData = ByteData.sublistView(bytes);
  await FontLoader(family)
    ..addFont(Future<ByteData>.value(byteData))
    ..load();
}

/// 启动时把上次导入的字体重新加载进引擎（家族名 + 路径来自 [customFontsKey]）。
Future<void> loadSavedCustomFonts() async {
  SharedPreferences prefs;
  try {
    prefs = await SharedPreferences.getInstance();
  } catch (_) {
    return;
  }
  final String raw = prefs.getString(customFontsKey) ?? '';
  if (raw.isEmpty) return;
  Object? decoded;
  try {
    decoded = jsonDecode(raw);
  } catch (_) {
    return;
  }
  if (decoded is! List) return;
  for (final Object? entry in decoded) {
    if (entry is! Map) continue;
    final String family = '${entry['name'] ?? ''}'.trim();
    final String path = '${entry['path'] ?? ''}'.trim();
    if (family.isEmpty || path.isEmpty) continue;
    final File file = File(path);
    if (!await file.exists()) continue;
    try {
      await _loadFontFamily(family, await file.readAsBytes());
    } catch (_) {
      // 单个文件坏掉不影响其它字体。
    }
    registerCustomFont(family, path: path);
  }
}

/// v3.13 AC7 反向：把开源阅读里当前选的字体拿到 App 来用。
///
/// - 开源阅读用的是字体文件路径（`ReadBookConfig.textFont`）；复制进 App 的 `fonts/` 目录，
///   用 `FontLoader` 注册并写进导入字体记录；
/// - 只有 App 自己**没有**选自定义字体时才采纳（用户在 App 里选过自定义字体就以 App 为准）；
/// - 采纳后把 `reader_font_id` 设为该字体，自带阅读器下次打开就用它。
/// - 系统默认（空路径）/ 文件不存在 / 非 Android → 什么都不做。
Future<void> syncFontFromLegado() async {
  try {
    final Map<String, Object>? font = await const LegadoBridge().getFont();
    if (font == null || font['exists'] != true) return;
    final String sourcePath = '${font['path'] ?? ''}'.trim();
    if (sourcePath.isEmpty) return;
    final File source = File(sourcePath);
    if (!await source.exists()) return;

    final SharedPreferences prefs = await SharedPreferences.getInstance();
    final String currentId = prefs.getString(ReaderPrefsKeys.kFontId) ?? '';
    // v3.14：用户在 App 里明确选过字体（且不是上次从开源阅读采纳的）就以 App 为准，
    // 不再每次启动被开源阅读的字体覆盖；没选过（或上次就是跟着开源阅读变的）才采纳。
    final ConfigStore? cfgStore = ConfigStore.instance;
    if (cfgStore != null && cfgStore.isUserSet(ReaderPrefsKeys.kFontId)) {
      final String? by = cfgStore.userSetBy(ReaderPrefsKeys.kFontId);
      if (by != 'legado') return;
    }
    final String baseName = source.path.split(Platform.pathSeparator).last;
    final String family = _fontFamilyName(baseName);
    if (family.isEmpty) return;
    if (currentId.startsWith('custom:') && currentId != 'custom:$family') return;

    final Directory support = await getApplicationSupportDirectory();
    final Directory fontsDir = Directory('${support.path}/fonts');
    if (!await fontsDir.exists()) await fontsDir.create(recursive: true);
    final String targetPath = '${fontsDir.path}/$family.ttf';
    final File target = File(targetPath);
    if (!await target.exists() || await target.length() != await source.length()) {
      await source.copy(targetPath);
    }
    final bool already = customFontPaths.containsKey('custom:$family');
    if (!already) {
      try {
        await _loadFontFamily(family, await target.readAsBytes());
      } catch (_) {
        // 解析失败也先登记路径：下次重启由 loadSavedCustomFonts 重试加载。
      }
      registerCustomFont(family, path: targetPath);
      await _persistCustomFonts();
    }
    if (currentId != 'custom:$family') {
      await prefs.setString(ReaderPrefsKeys.kFontId, 'custom:$family');
    }
    await cfgStore?.markUserSet(ReaderPrefsKeys.kFontId, by: 'legado');
  } catch (_) {
    // 拿不到开源阅读的字体（非 Android / 通道不可用）不影响启动。
  }
}

/// 把当前导入字体列表写回 `SharedPreferences`。
Future<void> _persistCustomFonts() async {
  final SharedPreferences prefs = await SharedPreferences.getInstance();
  final List<Map<String, String>> records = <Map<String, String>>[
    for (final ReaderFont font in customFonts)
      <String, String>{
        'name': font.family,
        'path': customFontPath(font.id),
      },
  ];
  await prefs.setString(customFontsKey, jsonEncode(records));
}

String _fontFamilyName(String fileName) {
  final String base = fileName.toLowerCase();
  final int dot = base.lastIndexOf('.');
  final String stem = dot > 0 ? base.substring(0, dot) : base;
  return stem.trim();
}