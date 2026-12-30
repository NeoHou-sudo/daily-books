/// 阅读界面样式（背景 / 字体 / 配色）与「照开源阅读」的阅读器配置。
///
/// 配置全部持久化在 `SharedPreferences` 的 `reader_*` 键下，与现有
/// `settings.reader_*`（Rust 引擎侧设置）并存互不影响：引擎侧只有
/// 主题 / 字号 / 行距 / TTS 三项，其余（页边距、翻页方式、亮度、书签……）
/// 由本文件负责读写。
library;

import 'dart:convert';

import 'package:flutter/material.dart';
import 'package:flutter/services.dart' show MethodChannel, MissingPluginException;
import 'package:shared_preferences/shared_preferences.dart';

import '../config/config_store.dart';

/// 电量通道的原生方法名。
const String batteryChannelName = 'dailybooks/battery';

/// 读一次系统电量（0.0–1.0）。
///
/// 走原生 `MethodChannel("dailybooks/battery")`（`MainActivity` 里实现），
/// 不新增第三方依赖；取不到（非 Android / 通道未就绪）返回 `null`，
/// 界面按「不显示电量」处理。
Future<double?> readBatteryLevel() async {
  try {
    final MethodChannel channel = MethodChannel(batteryChannelName);
    final Object? raw = await channel.invokeMethod<double>('level');
    if (raw is num) {
      final double value = raw.toDouble();
      if (!value.isFinite) return null;
      return value.clamp(0.0, 1.0).toDouble();
    }
  } on MissingPluginException {
    // 桌面 / 模拟器里没有原生实现：不显示电量即可。
  } catch (_) {
    // 通道未注册或调用失败：同样静默降级。
  }
  return null;
}

/// 把页眉 / 页脚某一栏的内容算成显示文本。
///
/// [now] 供「时间」栏用（传 `null` 表示尚未取到时间）；
/// [battery] 供「电量」栏用（`null` 时该栏显示为空，不硬编造数字）。
String headerFieldText(
  ReaderHeaderField field, {
  String chapter = '',
  String title = '',
  DateTime? now,
  double? battery,
  int page = 0,
  int totalPages = 0,
  double percent = 0,
}) {
  switch (field) {
    case ReaderHeaderField.none:
      return '';
    case ReaderHeaderField.chapter:
      return chapter.trim();
    case ReaderHeaderField.title:
      return title.trim();
    case ReaderHeaderField.time:
      if (now == null) return '';
      String two(int v) => v.toString().padLeft(2, '0');
      return '${two(now.hour)}:${two(now.minute)}';
    case ReaderHeaderField.battery:
      if (battery == null) return '';
      return '${(battery * 100).round()}%';
    case ReaderHeaderField.page:
      if (totalPages <= 0) return page > 0 ? '$page' : '';
      return '$page/$totalPages';
    case ReaderHeaderField.progress:
      return '${(percent.clamp(0.0, 1.0) * 100).round()}%';
  }
}

/// 阅读界面配色：正文背景、菜单底色、分割线、正文色、次要文字色。
///
/// `hexBackground` / `hexForeground` 供 EPUB / PDF 的 WebView 使用
/// （沿用现有 [EpubReaderView.backgroundColorHex] 的参数格式）。
class ReaderPalette {
  const ReaderPalette({
    required this.id,
    required this.label,
    required this.background,
    required this.foreground,
    required this.panel,
    required this.border,
    required this.muted,
    required this.hexBackground,
    required this.hexForeground,
  });

  final String id;
  final String label;
  final Color background;
  final Color foreground;
  final Color panel;
  final Color border;
  final Color muted;
  final String hexBackground;
  final String hexForeground;

  /// 背景偏暗（判断夜间样式，用于阴影、遮罩的取色）。
  /// 背景本身够暗才算夜间（不能先叠一层半透明黑，那样浅色背景也会被判成夜间）。
  bool get isDark => background.computeLuminance() < 0.35;

  /// 用自定义背景色替换（开源阅读的「自定义颜色」）；其余配色跟随原主题。
  ReaderPalette copyWithBackground(Color background) => ReaderPalette(
        id: id,
        label: label,
        background: background,
        foreground: foreground,
        panel: panel,
        border: border,
        muted: muted,
        hexBackground: _hexOf(background),
        hexForeground: hexForeground,
      );

  static String _hexOf(Color color) {
    final int value = color.value & 0xFFFFFF;
    return '#${value.toRadixString(16).padLeft(6, '0')}';
  }
}

/// 开源阅读风格的预置背景：纸白、米黄、羊皮纸、淡绿、灰色、夜间黑。
const List<ReaderPalette> readerPalettes = <ReaderPalette>[
  ReaderPalette(
    id: 'white',
    label: '纸白',
    background: Color(0xFFFCFCFC),
    foreground: Color(0xFF1F1F1F),
    panel: Color(0xFFF5F5F5),
    border: Color(0xFFE4E4E4),
    muted: Color(0xFF777777),
    hexBackground: '#FCFCFC',
    hexForeground: '#1F1F1F',
  ),
  ReaderPalette(
    id: 'warm',
    label: '米黄',
    background: Color(0xFFF4EFE4),
    foreground: Color(0xFF25322A),
    panel: Color(0xFFFBF7EE),
    border: Color(0xFFE3D8C4),
    muted: Color(0xFF6B746C),
    hexBackground: '#F4EFE4',
    hexForeground: '#25322A',
  ),
  ReaderPalette(
    id: 'sepia',
    label: '羊皮纸',
    background: Color(0xFFF0E6D2),
    foreground: Color(0xFF4A3B2A),
    panel: Color(0xFFE9DCC0),
    border: Color(0xFFD8C7A4),
    muted: Color(0xFF7A6A55),
    hexBackground: '#F0E6D2',
    hexForeground: '#4A3B2A',
  ),
  ReaderPalette(
    id: 'green',
    label: '淡绿',
    background: Color(0xFFEFF1E4),
    foreground: Color(0xFF2E3A2B),
    panel: Color(0xFFF7F8F0),
    border: Color(0xFFD6DBC6),
    muted: Color(0xFF6E7A6B),
    hexBackground: '#EFF1E4',
    hexForeground: '#2E3A2B',
  ),
  ReaderPalette(
    id: 'grey',
    label: '浅灰',
    background: Color(0xFFEDEDED),
    foreground: Color(0xFF262626),
    panel: Color(0xFFF6F6F6),
    border: Color(0xFFDBDBDB),
    muted: Color(0xFF767676),
    hexBackground: '#EDEDED',
    hexForeground: '#262626',
  ),
  ReaderPalette(
    id: 'dark',
    label: '夜间黑',
    background: Color(0xFF151614),
    foreground: Color(0xFFC9C6BC),
    panel: Color(0xFF1F201D),
    border: Color(0xFF33352F),
    muted: Color(0xFF8E8C84),
    hexBackground: '#151614',
    hexForeground: '#C9C6BC',
  ),
  ReaderPalette(
    id: 'pure_black',
    label: '纯黑',
    background: Color(0xFF000000),
    foreground: Color(0xFFB0B0B0),
    panel: Color(0xFF141414),
    border: Color(0xFF2A2A2A),
    muted: Color(0xFF7D7D7D),
    hexBackground: '#000000',
    hexForeground: '#B0B0B0',
  ),
];

ReaderPalette readerPaletteById(String? id) {
  for (final ReaderPalette palette in readerPalettes) {
    if (palette.id == id) return palette;
  }
  return readerPalettes.first;
}

/// 字体类型（`family` 为空表示跟随系统默认）。
class ReaderFont {
  const ReaderFont({required this.id, required this.label, required this.family});

  final String id;
  final String label;
  final String family;
}

const List<ReaderFont> readerFonts = <ReaderFont>[
  ReaderFont(id: 'serif', label: '衬线（宋体）', family: 'Noto Serif CJK SC'),
  ReaderFont(id: 'sans', label: '无衬线（黑体）', family: 'Noto Sans CJK SC'),
];

/// 运行时导入的自定义字体（「导入字体」写入 [registerCustomFont] 的字体）。
final List<ReaderFont> customFonts = <ReaderFont>[];

/// 导入字体的家族 id → 本机文件路径（写回 `SharedPreferences` 时要带路径）。
final Map<String, String> customFontPaths = <String, String>{};

/// 取某个导入字体的本机路径；没有记录时返回空串。
String customFontPath(String fontId) => customFontPaths[fontId] ?? '';

/// `SharedPreferences` 里存导入字体记录的键（JSON 数组 `[{name, path}]`）。
const String customFontsKey = 'reader_custom_fonts';

/// 用「家族名 + 文件路径」注册一个导入的字体。
///
/// 家族名来自文件名去扩展名（导入时用 `FontLoader` 加载的就是这个名），
/// 界面上显示成「（已导入）名字」。重复注册同一个家族名会被跳过。
ReaderFont? registerCustomFont(String family, {String? path}) {
  final String id = 'custom:$family';
  for (final ReaderFont font in customFonts) {
    if (font.id == id) return font;
  }
  if (path != null && path.isNotEmpty) customFontPaths[id] = path;
  final ReaderFont font = ReaderFont(
    id: id,
    label: '（已导入）$family',
    family: family,
  );
  customFonts.add(font);
  return font;
}

/// 清空导入字体列表（主要用于单测里隔离状态）。
void clearCustomFonts() {
  customFonts.clear();
  customFontPaths.clear();
}

/// 界面 / 正文取字体时统一走这里：预置字体 + 运行时导入字体合并，保持原有顺序。
List<ReaderFont> readerFontList() {
  if (customFonts.isEmpty) return readerFonts;
  final List<ReaderFont> all = <ReaderFont>[...readerFonts, ...customFonts];
  return all;
}

ReaderFont readerFontById(String? id) {
  for (final ReaderFont font in readerFontList()) {
    if (font.id == id) return font;
  }
  return readerFonts.first;
}

/// 正文字重：0 = 正常，1 = 粗体，2 = 细体。
enum ReaderFontWeight {
  normal(0, '正常'),
  bold(1, '粗体'),
  light(2, '细体');

  const ReaderFontWeight(this.id, this.label);

  final int id;
  final String label;

  static ReaderFontWeight byId(int? id) {
    for (final ReaderFontWeight weight in ReaderFontWeight.values) {
      if (weight.id == id) return weight;
    }
    return ReaderFontWeight.normal;
  }
}

/// 翻页方式。
enum ReaderPageTurn {
  cover('cover', '覆盖'),
  swipe('swipe', '滑动'),
  simulation('simulation', '仿真'),
  none('none', '无动画'),
  scroll('scroll', '上下滚动'),
  fade('fade', '淡入淡出');

  const ReaderPageTurn(this.id, this.label);
  final String id;
  final String label;

  static ReaderPageTurn byId(String? id) {
    for (final ReaderPageTurn turn in ReaderPageTurn.values) {
      if (turn.id == id) return turn;
    }
    return ReaderPageTurn.cover;
  }

  /// 该方式下是否使用连续滚动布局（TXT 也需要按整本滚动，不走分页）。
  bool get usesScroll => this == ReaderPageTurn.scroll;
}

/// 正文水平对齐方式。
enum ReaderAlign {
  left('left', '左对齐'),
  justify('justify', '两端对齐');

  const ReaderAlign(this.id, this.label);
  final String id;
  final String label;

  static ReaderAlign byId(String? id) {
    for (final ReaderAlign align in ReaderAlign.values) {
      if (align.id == id) return align;
    }
    return ReaderAlign.left;
  }
}

/// 点击区域行为。
enum ReaderTapMode {
  page('page', '左右翻页'),
  scroll('scroll', '上下翻页');

  const ReaderTapMode(this.id, this.label);
  final String id;
  final String label;

  static ReaderTapMode byId(String? id) {
    for (final ReaderTapMode mode in ReaderTapMode.values) {
      if (mode.id == id) return mode;
    }
    return ReaderTapMode.page;
  }
}

// ------------------------------------------------------------------ 页眉 / 页脚

/// 页眉 / 页脚某一栏能显示的内容。
enum ReaderHeaderField {
  none('none', '无'),
  chapter('chapter', '章节名'),
  title('title', '书名'),
  time('time', '时间'),
  battery('battery', '电量'),
  page('page', '页码'),
  progress('progress', '全书进度');

  const ReaderHeaderField(this.id, this.label);

  final String id;
  final String label;

  static ReaderHeaderField byId(String? id) {
    for (final ReaderHeaderField field in ReaderHeaderField.values) {
      if (field.id == id) return field;
    }
    return ReaderHeaderField.none;
  }
}

/// 页眉 / 页脚的一条配置：左 / 中 / 右三栏，可整体开关。
class ReaderHeaderConfig {
  const ReaderHeaderConfig({
    this.enabled = true,
    this.left = ReaderHeaderField.chapter,
    this.middle = ReaderHeaderField.none,
    this.right = ReaderHeaderField.time,
  });

  final bool enabled;
  final ReaderHeaderField left;
  final ReaderHeaderField middle;
  final ReaderHeaderField right;

  /// 这一条是否有内容要显示。
  bool get visible =>
      enabled &&
      (left != ReaderHeaderField.none ||
          middle != ReaderHeaderField.none ||
          right != ReaderHeaderField.none);

  Map<String, Object?> toJson() => <String, Object?>{
        'enabled': enabled,
        'left': left.id,
        'middle': middle.id,
        'right': right.id,
      };

  String encode() => jsonEncode(toJson());

  static ReaderHeaderConfig? decode(String? raw) {
    if (raw == null || raw.trim().isEmpty) return null;
    try {
      final Object? decoded = jsonDecode(raw);
      if (decoded is! Map) return null;
      return ReaderHeaderConfig(
        enabled: decoded['enabled'] != false,
        left: ReaderHeaderField.byId('${decoded['left'] ?? ''}'),
        middle: ReaderHeaderField.byId('${decoded['middle'] ?? ''}'),
        right: ReaderHeaderField.byId('${decoded['right'] ?? ''}'),
      );
    } catch (_) {
      return null;
    }
  }

  ReaderHeaderConfig copyWith({
    bool? enabled,
    ReaderHeaderField? left,
    ReaderHeaderField? middle,
    ReaderHeaderField? right,
  }) {
    return ReaderHeaderConfig(
      enabled: enabled ?? this.enabled,
      left: left ?? this.left,
      middle: middle ?? this.middle,
      right: right ?? this.right,
    );
  }
}

// ------------------------------------------------------------------ 九宫格点击区域

/// 阅读正文一次点击要执行的动作。
enum ReaderClickAction {
  none('none', '不响应'),
  menu('menu', '菜单'),
  next('next', '下一页'),
  prev('prev', '上一页'),
  chapterNext('chapterNext', '下一章'),
  chapterPrev('chapterPrev', '上一章'),
  ttsPrev('ttsPrev', '朗读上一段'),
  ttsNext('ttsNext', '朗读下一段'),
  bookmark('bookmark', '加书签'),
  toc('toc', '目录'),
  search('search', '全文搜索'),
  ttsToggle('ttsToggle', '朗读暂停继续');

  const ReaderClickAction(this.id, this.label);

  final String id;
  final String label;

  static ReaderClickAction byId(String? id) {
    for (final ReaderClickAction action in ReaderClickAction.values) {
      if (action.id == id) return action;
    }
    return ReaderClickAction.none;
  }
}

/// 九宫格点击区域（3×3，索引 0–8：第一行 → 第三行，每行左 → 右）。
class ReaderClickActions {
  const ReaderClickActions(this.cells);

  final List<ReaderClickAction> cells;

  static const int cellCount = 9;

  /// 默认动作表（左列上一页 / 右列下一页 / 中中菜单）。
  static const ReaderClickActions defaultClickActions = ReaderClickActions(<ReaderClickAction>[
    ReaderClickAction.prev,
    ReaderClickAction.menu,
    ReaderClickAction.next,
    ReaderClickAction.prev,
    ReaderClickAction.menu,
    ReaderClickAction.next,
    ReaderClickAction.prev,
    ReaderClickAction.menu,
    ReaderClickAction.next,
  ]);

  ReaderClickAction cellAt(int index) {
    if (index < 0 || index >= cellCount) return ReaderClickAction.none;
    return cells[index];
  }

  Map<String, Object?> toJson() => <String, Object?>{
        'cells': <String>[for (final ReaderClickAction a in cells) a.id],
      };

  String encode() => jsonEncode(toJson());

  static ReaderClickActions? decode(String? raw) {
    if (raw == null || raw.trim().isEmpty) return null;
    try {
      final Object? decoded = jsonDecode(raw);
      if (decoded is! Map) return null;
      final Object? cellsRaw = decoded['cells'];
      if (cellsRaw is! List) return null;
      final List<ReaderClickAction> cells = <ReaderClickAction>[];
      for (int i = 0; i < cellCount; i++) {
        cells.add(ReaderClickAction.byId(i < cellsRaw.length ? '${cellsRaw[i]}' : ''));
      }
      return ensureMenuCell(ReaderClickActions(cells));
    } catch (_) {
      return null;
    }
  }

  /// 规则：九格里必须有一格是「菜单」，否则把中中格强制恢复成菜单。
  static ReaderClickActions ensureMenuCell(ReaderClickActions actions) {
    if (actions.cells.any((ReaderClickAction a) => a == ReaderClickAction.menu)) {
      return actions;
    }
    return ReaderClickActions(<ReaderClickAction>[
      for (int i = 0; i < cellCount; i++)
        (i == 4 ? ReaderClickAction.menu : actions.cells[i]),
    ]);
  }
}

/// 屏幕方向。
enum ReaderOrientation {
  portrait('portrait', '竖屏'),
  landscape('landscape', '横屏'),
  auto('auto', '跟随内容');

  const ReaderOrientation(this.id, this.label);
  final String id;
  final String label;

  static ReaderOrientation byId(String? id) {
    for (final ReaderOrientation orientation in ReaderOrientation.values) {
      if (orientation.id == id) return orientation;
    }
    return ReaderOrientation.auto;
  }
}

/// 亮度调节方式。
enum ReaderLightMode {
  system('system', '系统'),
  overlay('overlay', '遮罩');

  const ReaderLightMode(this.id, this.label);
  final String id;
  final String label;

  static ReaderLightMode byId(String? id) {
    for (final ReaderLightMode mode in ReaderLightMode.values) {
      if (mode.id == id) return mode;
    }
    return ReaderLightMode.system;
  }
}

double clampD(double value, double min, double max) {
  if (!value.isFinite) return min;
  if (value < min) return min;
  if (value > max) return max;
  return value;
}

int clampI(int value, int min, int max) => value < min ? min : (value > max ? max : value);

/// 阅读器配置（纯数据 + `SharedPreferences` 读写），可脱离界面单测。
class ReaderConfig {
  ReaderConfig({
    this.pageTurn = ReaderPageTurn.cover,
    this.fontId = 'serif',
    this.paletteId = 'warm',
    this.followSystem = true,
    this.fontSize = 18,
    this.lineHeight = 1.8,
    this.paragraphSpacing = 10,
    this.marginTop = 12,
    this.marginBottom = 12,
    this.marginLeft = 20,
    this.marginRight = 20,
    this.alignment = ReaderAlign.left,
    this.firstLineIndent = 0,
    this.customBg = '',
    this.customFg = '',
    this.lightMode = ReaderLightMode.system,
    this.brightness = 0.5,
    this.tapMode = ReaderTapMode.page,
    this.autoSpeed = 3.0,
    this.orientation = ReaderOrientation.auto,
    this.immersive = true,
    this.volumeKey = true,
    this.pageAnimSpeed = defaultPageAnimSpeed,
    this.fontWeight = ReaderFontWeight.normal,
    this.header = const ReaderHeaderConfig(),
    this.footer = const ReaderHeaderConfig(
      enabled: true,
      left: ReaderHeaderField.time,
      right: ReaderHeaderField.page,
    ),
    this.clickActions = ReaderClickActions.defaultClickActions,
  });

  ReaderPageTurn pageTurn;
  String fontId;
  String paletteId;

  /// 背景色跟随手机深浅色：手机是深色主题时自动用「夜间黑」，浅色主题时用「米黄」。
  /// 用户在设置里手动选了某个背景色就关掉它（[paletteId] 生效）。
  bool followSystem;
  double fontSize;
  double lineHeight;
  double paragraphSpacing;
  double marginTop;
  double marginBottom;
  double marginLeft;
  double marginRight;
  ReaderAlign alignment;
  int firstLineIndent;
  String customBg;
  String customFg;
  ReaderLightMode lightMode;
  double brightness;
  ReaderTapMode tapMode;
  double autoSpeed;
  ReaderOrientation orientation;
  bool immersive;
  bool volumeKey;

  /// 翻页动画时长（毫秒，150–600）。
  double pageAnimSpeed;

  /// 正文字重（正常 / 粗体 / 细体）。
  ReaderFontWeight fontWeight;

  /// 页眉配置。
  ReaderHeaderConfig header;

  /// 页脚配置。
  ReaderHeaderConfig footer;

  /// 九宫格点击区域动作。
  ReaderClickActions clickActions;

  static const double minFontSize = 12;
  static const double maxFontSize = 32;
  static const double minLineHeight = 1.2;
  static const double maxLineHeight = 3.0;
  static const double minAutoSpeed = 0.5;
  static const double maxAutoSpeed = 60;
  static const double minPageAnimSpeed = 150;
  static const double maxPageAnimSpeed = 600;
  static const double defaultPageAnimSpeed = 300;

  /// 由 Rust 引擎侧设置（`settings.get` 返回的 `reader_*`）初始化，
  /// 保持与旧阅读页一致：主题 / 字号 / 行距沿用引擎键。
  factory ReaderConfig.fromSettings(Map<String, dynamic> settings) {
    final ReaderConfig config = ReaderConfig();
    final String theme = _stringOf(settings['reader_theme']);
    config.paletteId = theme.isNotEmpty ? theme : config.paletteId;
    config.fontSize = clampD(_doubleOf(settings['reader_font_size'], 18), minFontSize, maxFontSize);
    config.lineHeight =
        clampD(_doubleOf(settings['reader_line_height'], 1.8), minLineHeight, maxLineHeight);
    return config;
  }

  /// 从 `SharedPreferences` 读取；缺省项保持默认值（不覆盖已有设置）。
  static ReaderConfig fromPrefs(SharedPreferences prefs) {
    final ReaderConfig config = ReaderConfig();
    config.pageTurn = ReaderPageTurn.byId(prefs.getString(kPageTurn));
    config.fontId = prefs.getString(kFontId) ?? config.fontId;
    config.paletteId = prefs.getString(kPaletteId) ?? config.paletteId;
    config.followSystem = prefs.getBool(kFollowSystem) ?? config.followSystem;
    config.fontSize = clampD(_prefsGetDouble(prefs, kFontSize, config.fontSize), minFontSize,
        maxFontSize);
    config.lineHeight = clampD(_prefsGetDouble(prefs, kLineHeight, config.lineHeight),
        minLineHeight, maxLineHeight);
    config.paragraphSpacing = clampD(_prefsGetDouble(prefs, kParagraphSpacing,
        config.paragraphSpacing), 0, 60);
    config.marginTop = clampD(_prefsGetDouble(prefs, kMarginTop, config.marginTop), 0, 100);
    config.marginBottom = clampD(_prefsGetDouble(prefs, kMarginBottom, config.marginBottom), 0, 100);
    config.marginLeft = clampD(_prefsGetDouble(prefs, kMarginLeft, config.marginLeft), 0, 100);
    config.marginRight = clampD(
        _prefsGetDouble(prefs, kMarginRight, config.marginRight), 0, 100);
    config.alignment = ReaderAlign.byId(prefs.getString(kAlignment));
    config.firstLineIndent = clampI(prefs.getInt(kFirstLineIndent) ?? 0, 0, 10);
    config.customBg = prefs.getString(kCustomBg) ?? '';
    config.customFg = prefs.getString(kCustomFg) ?? '';
    config.lightMode = ReaderLightMode.byId(prefs.getString(kLightMode));
    config.brightness = clampD(_prefsGetDouble(prefs, kBrightness, config.brightness), 0, 1);
    config.tapMode = ReaderTapMode.byId(prefs.getString(kTapMode));
    config.autoSpeed = clampD(_prefsGetDouble(prefs, kAutoSpeed, config.autoSpeed),
        minAutoSpeed, maxAutoSpeed);
    config.orientation = ReaderOrientation.byId(prefs.getString(kOrientation));
    config.immersive = prefs.getBool(kImmersive) ?? true;
    config.volumeKey = prefs.getBool(kVolumeKey) ?? true;
    config.pageAnimSpeed = clampD(
        _prefsGetDouble(prefs, kPageAnimSpeed, config.pageAnimSpeed),
        minPageAnimSpeed,
        maxPageAnimSpeed);
    config.fontWeight =
        ReaderFontWeight.byId(prefs.getInt(kFontWeight) ?? ReaderFontWeight.normal.id);
    config.header =
        ReaderHeaderConfig.decode(prefs.getString(kHeader)) ?? const ReaderHeaderConfig();
    config.footer = ReaderHeaderConfig.decode(prefs.getString(kFooter)) ??
        const ReaderHeaderConfig(
          enabled: true,
          left: ReaderHeaderField.time,
          right: ReaderHeaderField.page,
        );
    config.clickActions =
        ReaderClickActions.decode(prefs.getString(kClickActions)) ??
            ReaderClickActions.defaultClickActions;
    return config;
  }

  static double _prefsGetDouble(SharedPreferences prefs, String key, double fallback) {
    final double? value = prefs.getDouble(key);
    return value ?? fallback;
  }

  /// 把当前配置整体写回 `SharedPreferences`（覆盖全部键，保证「读到的一定是我写的」）。
  Future<void> persist(SharedPreferences prefs) async {
    final Map<String, Object?> pending = <String, Object?>{
      kPageTurn: pageTurn.id,
      kFontId: fontId,
      kPaletteId: paletteId,
      kFollowSystem: followSystem,
      kFontSize: fontSize,
      kLineHeight: lineHeight,
      kParagraphSpacing: paragraphSpacing,
      kMarginTop: marginTop,
      kMarginBottom: marginBottom,
      kMarginLeft: marginLeft,
      kMarginRight: marginRight,
      kAlignment: alignment.id,
      kFirstLineIndent: firstLineIndent,
      kCustomBg: customBg,
      kCustomFg: customFg,
      kLightMode: lightMode.id,
      kBrightness: brightness,
      kTapMode: tapMode.id,
      kAutoSpeed: autoSpeed,
      kOrientation: orientation.id,
      kImmersive: immersive,
      kVolumeKey: volumeKey,
      kPageAnimSpeed: pageAnimSpeed,
      kFontWeight: fontWeight.id,
      kHeader: header.encode(),
      kFooter: footer.encode(),
      kClickActions: clickActions.encode(),
    };
    for (final MapEntry<String, Object?> entry in pending.entries) {
      final Object? value = entry.value;
      if (value is bool) {
        await prefs.setBool(entry.key, value);
      } else if (value is int) {
        await prefs.setInt(entry.key, value);
      } else if (value is double) {
        await prefs.setDouble(entry.key, value);
      } else {
        await prefs.setString(entry.key, '$value');
      }
    }
    // v3.14：阅读设置改动后写进统一配置文件（延迟合并，滑块拖动不会连写）。
    ConfigStore.schedulePersist();
  }

  /// 自定义文字色是否启用（空串表示用主题色）。
  bool get useCustomForeground => customFg.isNotEmpty;

  /// 自定义背景色是否启用。
  bool get useCustomBackground => customBg.isNotEmpty;

  /// 页眉里是否显示了「时间」栏（时间每秒刷新的重绘只在需要时才做）。
  bool get headerUsesTime => _headerUsesTime(header);

  /// 页脚里是否显示了「时间」栏。
  bool get footerUsesTime => _headerUsesTime(footer);

  static bool _headerUsesTime(ReaderHeaderConfig config) =>
      config.left == ReaderHeaderField.time ||
          config.middle == ReaderHeaderField.time ||
          config.right == ReaderHeaderField.time;
}

/// `SharedPreferences` 键名（`reader_*`，与引擎侧 `settings.reader_*` 区分）。
abstract final class ReaderPrefsKeys {
  static const String kPageTurn = 'reader_page_turn';
  static const String kFontId = 'reader_font_id';
  static const String kPaletteId = 'reader_palette_id';
  static const String kFollowSystem = 'reader_follow_system';
  static const String kFontSize = 'reader_font_size_pref';
  static const String kLineHeight = 'reader_line_height_pref';
  static const String kParagraphSpacing = 'reader_paragraph_spacing';
  static const String kMarginTop = 'reader_margin_top';
  static const String kMarginBottom = 'reader_margin_bottom';
  static const String kMarginLeft = 'reader_margin_left';
  static const String kMarginRight = 'reader_margin_right';
  static const String kAlignment = 'reader_alignment';
  static const String kFirstLineIndent = 'reader_first_line_indent';
  static const String kCustomBg = 'reader_custom_bg';
  static const String kCustomFg = 'reader_custom_fg';
  static const String kLightMode = 'reader_light_mode';
  static const String kBrightness = 'reader_brightness';
  static const String kTapMode = 'reader_tap_mode';
  static const String kAutoSpeed = 'reader_auto_speed';
  static const String kOrientation = 'reader_orientation';
  static const String kImmersive = 'reader_immersive';
  static const String kVolumeKey = 'reader_volume_key';
  static const String kPageAnimSpeed = 'reader_page_anim_speed';
  static const String kFontWeight = 'reader_font_weight';
  static const String kHeader = 'reader_header';
  static const String kFooter = 'reader_footer';
  static const String kClickActions = 'reader_click_actions';
}

// 供 [ReaderConfig.fromPrefs] 直接引用键名。
const String kPageTurn = ReaderPrefsKeys.kPageTurn;
const String kFontId = ReaderPrefsKeys.kFontId;
const String kPaletteId = ReaderPrefsKeys.kPaletteId;
const String kFollowSystem = ReaderPrefsKeys.kFollowSystem;
const String kFontSize = ReaderPrefsKeys.kFontSize;
const String kLineHeight = ReaderPrefsKeys.kLineHeight;
const String kParagraphSpacing = ReaderPrefsKeys.kParagraphSpacing;
const String kMarginTop = ReaderPrefsKeys.kMarginTop;
const String kMarginBottom = ReaderPrefsKeys.kMarginBottom;
const String kMarginLeft = ReaderPrefsKeys.kMarginLeft;
const String kMarginRight = ReaderPrefsKeys.kMarginRight;
const String kAlignment = ReaderPrefsKeys.kAlignment;
const String kFirstLineIndent = ReaderPrefsKeys.kFirstLineIndent;
const String kCustomBg = ReaderPrefsKeys.kCustomBg;
const String kCustomFg = ReaderPrefsKeys.kCustomFg;
const String kLightMode = ReaderPrefsKeys.kLightMode;
const String kBrightness = ReaderPrefsKeys.kBrightness;
const String kTapMode = ReaderPrefsKeys.kTapMode;
const String kAutoSpeed = ReaderPrefsKeys.kAutoSpeed;
const String kOrientation = ReaderPrefsKeys.kOrientation;
const String kImmersive = ReaderPrefsKeys.kImmersive;
const String kVolumeKey = ReaderPrefsKeys.kVolumeKey;
const String kPageAnimSpeed = ReaderPrefsKeys.kPageAnimSpeed;
const String kFontWeight = ReaderPrefsKeys.kFontWeight;
const String kHeader = ReaderPrefsKeys.kHeader;
const String kFooter = ReaderPrefsKeys.kFooter;
const String kClickActions = ReaderPrefsKeys.kClickActions;

String _stringOf(Object? raw) {
  if (raw == null) return '';
  return '$raw'.trim();
}

double _doubleOf(Object? raw, double fallback) {
  if (raw is num) {
    final double value = raw.toDouble();
    return value.isFinite ? value : fallback;
  }
  if (raw is String) {
    final double? parsed = double.tryParse(raw.trim());
    return (parsed != null && parsed.isFinite) ? parsed : fallback;
  }
  return fallback;
}

// ------------------------------------------------------------------ 书内搜索

/// 书内搜索的一个命中结果。
class BookSearchHit {
  const BookSearchHit({
    required this.offset,
    required this.snippet,
    this.page = 0,
    this.href = '',
    this.chapter = -1,
  });

  /// 关键词在正文里的字符偏移。
  final int offset;

  /// 命中位置前后各 20 字左右的片段（已压缩空白）。
  final String snippet;

  /// v3.13 整本搜索：命中的页（PDF，从 1 开始；0 = 不知道 / 不适用）。
  final int page;

  /// v3.13 整本搜索：命中的章节地址（EPUB 的 href；空 = 不适用）。
  final String href;

  /// v3.13 整本搜索：命中的章节序号（在线书 / EPUB 的章节下标；-1 = 不适用）。
  final int chapter;
}

/// 书内搜索的结果上限。
const int maxSearchResults = 200;

/// 片段里关键词前后各保留多少字。
const int searchContextChars = 20;

/// 在一整段正文里找关键词，返回命中列表（含片段与偏移），最多 [maxSearchResults] 条。
///
/// 纯函数，不依赖 Flutter，便于单测：
/// - 关键词与正文一律小写比较（英文大小写不敏感）；
/// - 片段取命中位置前后各 [searchContextChars] 字；
/// - 找不到关键词 / 空关键词 / 空正文返回空列表，不抛异常。
List<BookSearchHit> searchTextInBook(
  String text,
  String keyword, {
  int limit = maxSearchResults,
}) {
  final String needle = keyword.trim().toLowerCase();
  final String source = text;
  if (needle.isEmpty || source.isEmpty || limit <= 0) return const <BookSearchHit>[];

  final String lower = source.toLowerCase();
  final List<BookSearchHit> hits = <BookSearchHit>[];
  int from = 0;
  while (hits.length < limit) {
    final int pos = lower.indexOf(needle, from);
    if (pos < 0) break;
    final int begin = pos < searchContextChars ? 0 : pos - searchContextChars;
    final int rawEnd = pos + needle.length + searchContextChars;
    final int end = rawEnd > source.length ? source.length : rawEnd;
    final String raw =
        source.substring(begin, end).replaceAll(RegExp(r'\s+'), ' ').trim();
    hits.add(BookSearchHit(
      offset: pos,
      snippet: '${begin > 0 ? '…' : ''}$raw${end < source.length ? '…' : ''}',
    ));
    from = pos + needle.length;
  }
  return hits;
}

/// 把命中片段整理成界面上一行显示的形式（去掉多余空白）。
String formatSearchSnippet(String snippet) =>
    snippet.replaceAll(RegExp(r'\s+'), ' ').trim();

// ------------------------------------------------------------------ 换源

/// 换源候选：某个书源里搜到的一本同名（或近似）书。
class SourceSwitchCandidate {
  const SourceSwitchCandidate({
    required this.sourceId,
    required this.sourceName,
    required this.title,
    this.author = '',
    this.bookUrl = '',
    this.lastChapter = '',
    this.keyword = '',
  });

  /// 候选所在书源 id。
  final String sourceId;

  /// 书源名（界面显示）。
  final String sourceName;

  /// 书名。
  final String title;

  final String author;

  /// 书籍详情页地址（换源后写进 `source_url`）。
  final String bookUrl;

  /// 最新章节（界面显示）。
  final String lastChapter;

  /// 该候选是用哪个关键词搜到的。
  final String keyword;

  @override
  String toString() =>
      'SourceSwitchCandidate($sourceName / $title / $bookUrl)';
}

/// 把各书源的搜索结果合并去重成一份换源候选列表。
///
/// 纯函数，便于单测：
/// - 空关键词 / 空结果直接返回空；
/// - 去重键是「书源 id + 书名」，同一书源下同名只留第一条；
/// - 书名空的结果丢掉（换源后目录没法打开）；
/// - 上限 [limit]（默认 50 条）；
/// - 顺序保持输入顺序（先搜到的源排在前面）。
List<SourceSwitchCandidate> mergeSourceCandidates(
  List<List<SourceSwitchCandidate>> perSource, {
  int limit = 50,
}) {
  if (perSource.isEmpty || limit <= 0) return const <SourceSwitchCandidate>[];
  final List<SourceSwitchCandidate> out = <SourceSwitchCandidate>[];
  final Set<String> seen = <String>{};
  for (final List<SourceSwitchCandidate> group in perSource) {
    for (final SourceSwitchCandidate candidate in group) {
      if (out.length >= limit) return out;
      final String title = candidate.title.trim();
      if (title.isEmpty || candidate.sourceId.trim().isEmpty) continue;
      final String key = '${candidate.sourceId.trim()}\u0001$title';
      if (!seen.add(key)) continue;
      out.add(SourceSwitchCandidate(
        sourceId: candidate.sourceId.trim(),
        sourceName: candidate.sourceName.trim(),
        title: title,
        author: candidate.author.trim(),
        bookUrl: candidate.bookUrl.trim(),
        lastChapter: candidate.lastChapter.trim(),
        keyword: candidate.keyword,
      ));
    }
  }
  return out;
}