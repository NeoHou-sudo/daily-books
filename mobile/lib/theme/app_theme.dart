import 'package:flutter/material.dart';

/// 当前是否深色。由 `MaterialApp.builder` 在每帧按实际主题更新，
/// 供那些直接写死颜色的旧组件（kPaper/kCard/…）跟随主题切换。
bool kIsDark = false;

/// 暖纸色主题：背景 #f4efe4、主色 #b9632b、文字 #25322a。
Color get kPaper => kIsDark ? kDarkPaper : const Color(0xFFF4EFE4);
Color get kCard => kIsDark ? kDarkCard : const Color(0xFFFBF7EE);
Color get kInk => kIsDark ? kDarkInk : const Color(0xFF25322A);
const Color kPrimary = Color(0xFFB9632B);
Color get kLine => kIsDark ? kDarkLine : const Color(0xFFE3D8C4);
Color get kMuted => kIsDark ? kDarkMuted : const Color(0xFF6B746C);
const Color kDanger = Color(0xFFB3261E);
const Color kWarning = Color(0xFFE08A00);
const Color kSuccess = Color(0xFF3F7A46);

/// 深色主题配色（暖黑纸 + 琥珀主色）。
const Color kDarkPaper = Color(0xFF171512);
const Color kDarkCard = Color(0xFF211E19);
const Color kDarkInk = Color(0xFFEDE4D6);
const Color kDarkLine = Color(0xFF3A342C);
const Color kDarkMuted = Color(0xFFA79C8D);

/// 构建 Material 3 主题。
///
/// [fontFamily] 为空时跟随系统字体；[fontSize] / [lineHeight] 用于正文阅读
/// 与卡片正文，字号随系统无障碍缩放（不锁 textScaler）。
ThemeData buildAppTheme({
  Brightness brightness = Brightness.light,
  String fontFamily = '',
  double fontSize = 17,
  double lineHeight = 1.8,
}) {
  final bool dark = brightness == Brightness.dark;
  final Color background = dark ? kDarkPaper : kPaper;
  final Color surface = dark ? kDarkCard : kCard;
  final Color ink = dark ? kDarkInk : kInk;
  final Color line = dark ? kDarkLine : kLine;
  final Color muted = dark ? kDarkMuted : kMuted;

  final ColorScheme scheme = ColorScheme.fromSeed(
    seedColor: kPrimary,
    brightness: brightness,
  ).copyWith(
    primary: dark ? const Color(0xFFE08A4E) : kPrimary,
    onPrimary: Colors.white,
    surface: surface,
    onSurface: ink,
    outline: line,
    outlineVariant: line,
    error: kDanger,
  );

  final String? family = fontFamily.trim().isEmpty ? null : fontFamily.trim();
  final ThemeData base = ThemeData(
    useMaterial3: true,
    brightness: brightness,
    colorScheme: scheme,
    scaffoldBackgroundColor: background,
    cardColor: surface,
    dividerColor: line,
    fontFamily: family,
    splashFactory: InkSparkle.splashFactory,
  );

  final TextTheme text = base.textTheme.apply(
    fontFamily: family,
    bodyColor: ink,
    displayColor: ink,
  );

  return base.copyWith(
    textTheme: text.copyWith(
      // 正文字号只作用于阅读器正文，界面文字保持系统默认大小。
      bodyLarge: text.bodyLarge?.copyWith(height: lineHeight),
      bodyMedium: text.bodyMedium?.copyWith(height: lineHeight),
      bodySmall: text.bodySmall?.copyWith(color: muted),
    ),
    appBarTheme: AppBarTheme(
      backgroundColor: background,
      foregroundColor: ink,
      elevation: 0,
      scrolledUnderElevation: 0,
      centerTitle: false,
      titleTextStyle: text.titleLarge?.copyWith(
        color: ink,
        fontWeight: FontWeight.w600,
      ),
    ),
    navigationBarTheme: NavigationBarThemeData(
      backgroundColor: surface,
      indicatorColor: (dark ? const Color(0xFF4A2F1D) : const Color(0xFFF0D9C4)),
      elevation: 0,
      labelTextStyle: WidgetStateProperty.resolveWith<TextStyle?>(
        (Set<WidgetState> states) => text.labelMedium?.copyWith(
          color: states.contains(WidgetState.selected) ? scheme.primary : muted,
          fontWeight: states.contains(WidgetState.selected)
              ? FontWeight.w600
              : FontWeight.w400,
        ),
      ),
    ),
    cardTheme: CardThemeData(
      color: surface,
      elevation: 0,
      shape: RoundedRectangleBorder(
        borderRadius: BorderRadius.circular(18),
        side: BorderSide(color: line),
      ),
      margin: EdgeInsets.zero,
    ),
    dividerTheme: DividerThemeData(color: line, thickness: 1, space: 1),
    inputDecorationTheme: InputDecorationTheme(
      filled: true,
      fillColor: dark ? const Color(0xFF2A2620) : Colors.white,
      border: OutlineInputBorder(
        borderRadius: BorderRadius.circular(12),
        borderSide: BorderSide(color: line),
      ),
      enabledBorder: OutlineInputBorder(
        borderRadius: BorderRadius.circular(12),
        borderSide: BorderSide(color: line),
      ),
      focusedBorder: OutlineInputBorder(
        borderRadius: BorderRadius.circular(12),
        borderSide: BorderSide(color: scheme.primary, width: 1.5),
      ),
    ),
    snackBarTheme: SnackBarThemeData(
      backgroundColor: dark ? const Color(0xFF3A342C) : const Color(0xFF2E2A24),
      contentTextStyle: const TextStyle(color: Colors.white),
      behavior: SnackBarBehavior.floating,
    ),
  );
}
