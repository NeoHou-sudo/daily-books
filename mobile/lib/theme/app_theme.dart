import 'package:flutter/material.dart';

/// 暖纸色主题：背景 #f4efe4、主色 #b9632b、文字 #25322a。
const Color kPaper = Color(0xFFF4EFE4);
const Color kCard = Color(0xFFFBF7EE);
const Color kInk = Color(0xFF25322A);
const Color kPrimary = Color(0xFFB9632B);
const Color kLine = Color(0xFFE3D8C4);
const Color kMuted = Color(0xFF6B746C);
const Color kDanger = Color(0xFFB3261E);
const Color kSuccess = Color(0xFF3F7A46);

ThemeData buildAppTheme() {
  final ColorScheme scheme = ColorScheme.fromSeed(
    seedColor: kPrimary,
    brightness: Brightness.light,
  ).copyWith(
    primary: kPrimary,
    onPrimary: Colors.white,
    surface: kPaper,
    onSurface: kInk,
  );

  return ThemeData(
    useMaterial3: true,
    colorScheme: scheme,
    scaffoldBackgroundColor: kPaper,
    cardColor: kCard,
    dividerColor: kLine,
    appBarTheme: const AppBarTheme(
      backgroundColor: kPaper,
      foregroundColor: kInk,
      elevation: 0,
      scrolledUnderElevation: 0,
      centerTitle: false,
    ),
  );
}
